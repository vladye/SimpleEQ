//! The window: tabs, the graph with its points, and the side column.

use super::Core;
use super::design::{Measures, design, text as letters};
use super::parts::*;
use super::plot::{Levels, Plot};
use super::theme::{Palette, pal};
use crate::graph::{self, Step, kind_name};
use crate::headphones;
use crate::i18n::{self, db, hz, num, t};
use crate::presets;
use crate::state::HEAR_DB;
use crate::state::{Banner, Job, Side, Tone, format_name};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use simpleeq_core::MAX_BANDS;
use simpleeq_core::bus::Kind;
use simpleeq_core::model::{Band, GAIN_RANGE_DB, MAX_Q, MIN_Q};

actions!(simpleeq, [Undo, Redo, Remove, Left, Right, Up, Down, FineLeft, FineRight, FineUp, FineDown, Back]);

pub fn bind_keys(cx: &mut App) {
    let on = Some("SimpleEQ");
    cx.bind_keys([
        KeyBinding::new("ctrl-z", Undo, on),
        KeyBinding::new("ctrl-y", Redo, on),
        KeyBinding::new("ctrl-shift-z", Redo, on),
        KeyBinding::new("delete", Remove, on),
        KeyBinding::new("backspace", Remove, on),
        KeyBinding::new("left", Left, on),
        KeyBinding::new("right", Right, on),
        KeyBinding::new("up", Up, on),
        KeyBinding::new("down", Down, on),
        KeyBinding::new("shift-left", FineLeft, on),
        KeyBinding::new("shift-right", FineRight, on),
        KeyBinding::new("shift-up", FineUp, on),
        KeyBinding::new("shift-down", FineDown, on),
        KeyBinding::new("escape", Back, on),
    ]);
    bind_dial_keys(cx);
}

/// Measures that fit the size of the window.
#[derive(Clone, Copy)]
pub struct Sizes {
    pub width: f32,
    pub height: f32,
    pub m: Measures,
    pub small: bool,
    low: bool,
}

impl Sizes {
    fn of(window: &Window) -> Self {
        let size = window.viewport_size();
        let (width, height) = (size.width / px(1.), size.height / px(1.));
        let (small, large) = (width < 1100., width >= 1440.);
        let d = design();
        let m = if small {
            d.small
        } else if large {
            d.large
        } else {
            d.normal
        };
        Self { width, height, m, small, low: height < 700. }
    }
}

pub struct Desk {
    pub core: Core,
    pub plot: Entity<Plot>,
    levels: Entity<Levels>,
    focus: FocusHandle,
    pub search: Entity<InputState>,
    pub rename: Option<(Entity<InputState>, Subscription)>,
    _subs: Vec<Subscription>,
}

/// The plugin that is being dragged to another place.
#[derive(Clone)]
struct Carried {
    index: usize,
    name: String,
}

impl Render for Carried {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        div()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(6.))
            .bg(p.hover)
            .text_color(p.ink)
            .text_size(px(letters().body))
            .child(self.name.clone())
    }
}

/// A line of a menu. The chosen one has a tick.
fn entry(name: impl Into<SharedString>, below: Option<String>, on: bool) -> PopupMenuItem {
    let name = name.into();
    let label = name.clone();
    PopupMenuItem::element(move |_, cx| {
        let p = pal(cx);
        let title = if on { bold(name.clone()) } else { div().child(name.clone()) };
        let text = match &below {
            Some(below) => two_lines(title, small(below.clone(), p.muted)),
            None => div().flex_1().min_w_0().child(title.truncate()),
        };
        row()
            .w_full()
            .gap(px(8.))
            .h(px(if below.is_some() { 44. } else { 30. }))
            .text_size(px(letters().body))
            .child(text)
            .when(on, |d| d.child(Icon::Check.show(p.ink)))
    })
    .accessibility_label(label)
}

/// Something to do in a menu. It says what it does when the pointer rests on it.
fn action(name: &'static str, hint: &'static str) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| {
        row()
            .id(name)
            .w_full()
            .gap(px(8.))
            .h(px(30.))
            .text_size(px(letters().body))
            .tooltip(tip(hint))
            .child(div().flex_1().min_w_0().child(div().child(name).truncate()))
    })
    .accessibility_label(name)
}

impl Desk {
    pub fn new(core: Core, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        let _subs = vec![
            cx.observe(&core, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |desk, field, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    let text = field.read(cx).value().to_string();
                    desk.core.update(cx, |m, cx| {
                        m.search = text;
                        cx.notify();
                    });
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let (plot, levels) = (cx.new(|_| Plot::new(core.clone())), cx.new(|_| Levels::new(core.clone())));
        let mut desk = Self { core, plot, levels, focus, search, rename: None, _subs };
        let side = desk.core.read(cx).side;
        if matches!(side, Side::Picker | Side::Headphones) {
            desk.fill_search(window, cx);
        }
        desk
    }

    /// Lets the parts that follow the sound draw themselves again.
    pub fn move_on(&self, cx: &mut App) {
        if !self.core.read(cx).settings_open && self.core.update(cx, |m, _| m.wants_frame()) {
            self.plot.update(cx, |_, cx| cx.notify());
            if self.core.read(cx).side == Side::Main {
                self.levels.update(cx, |_, cx| cx.notify());
            }
        }
    }

    fn change(&self, cx: &mut App, f: impl FnOnce(&mut crate::state::SimpleEq)) {
        self.core.update(cx, |m, cx| {
            f(m);
            cx.notify();
        });
    }

    /// Puts the text to look for into the field and the cursor behind it.
    fn fill_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.core.read(cx);
        let text = m.search.clone();
        // Without a folder there is no field, and a focus nobody can see would swallow every key.
        let there = m.side == Side::Headphones || !m.settings.plugin_folders.is_empty();
        let hint = if m.side == Side::Headphones {
            t("Модель, наприклад EarPods", "Model, for example EarPods", "Модель, например EarPods")
        } else {
            t("Пошук", "Search", "Поиск")
        };
        self.search.update(cx, |s, cx| {
            s.set_placeholder(hint, window, cx);
            s.set_value(text, window, cx);
            if there {
                s.focus(window, cx);
            }
        });
        if !there {
            self.settle(window, cx);
        }
    }

    pub fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change(cx, |m| m.open_picker());
        self.fill_search(window, cx);
    }

    pub fn open_headphones(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change(cx, |m| m.open_headphones());
        self.fill_search(window, cx);
    }

    /// Back to the graph, so that its keys work.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = presets::shown(&self.core.read(cx).profile().name);
        let field = cx.new(|cx| InputState::new(window, cx).default_value(name));
        field.update(cx, |f, cx| {
            f.focus(window, cx);
            f.select_all(window, cx);
        });
        let end = cx.subscribe_in(&field, window, |desk, field, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) && desk.rename.take().is_some() {
                let name = field.read(cx).value().to_string();
                desk.change(cx, |m| m.rename_profile(&name));
                if matches!(e, InputEvent::PressEnter { .. }) {
                    desk.settle(window, cx);
                }
            }
        });
        self.rename = Some((field, end));
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.take().is_none() {
            self.change(cx, |m| {
                if m.news_open {
                    m.news_open = false;
                } else if m.side != Side::Main {
                    m.side = Side::Main;
                } else {
                    m.graph.selected = None;
                }
            });
        }
        self.settle(window, cx);
    }

    fn step(&self, step: Step, fine: bool, cx: &mut App) {
        self.change(cx, |m| {
            let kind = m.kind;
            if !m.settings_open {
                m.graph.step(m.settings[kind].profile_mut(), step, fine);
            }
        });
    }

    // ------------------------------------------------------------ top bar

    fn top(&self, window: &Window, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = pal(cx);
        let m = self.core.read(cx);
        let tab = |id: &'static str, icon: Icon, name: &'static str, tip_text: &'static str, on: bool| {
            let ink = p.ink;
            row()
                .id(id)
                .role(Role::Tab)
                .aria_label(name)
                .group("tab")
                .tab_index(0)
                .focus_visible(move |s| s.border_1().border_color(ink))
                .h(px(s.m.bar - 6.))
                .mt(px(6.))
                .pl(px(14.))
                .pr(px(16.))
                .gap(px(8.))
                .rounded_t(px(8.))
                .when(!tip_text.is_empty(), |d| d.tooltip(tip(tip_text)))
                .map(|d| if on { d.bg(p.stage).font_weight(FontWeight::SEMIBOLD) } else { d.text_color(p.muted) })
                .when(!on, |d| d.hover(move |s| s.text_color(ink)))
                .child(icon.show(if on { p.ink } else { p.muted }).group_hover("tab", move |s| s.text_color(ink)))
                .child(name)
        };
        let input = tab(
            "tab-input",
            Icon::Microphone,
            t("Вхід", "Input", "Вход"),
            t("Що чують інші: мікрофони", "What others hear: microphones", "Что слышат другие: микрофоны"),
            !m.settings_open && m.kind == Kind::Input,
        );
        let output = tab(
            "tab-output",
            Icon::Speaker,
            t("Вихід", "Output", "Выход"),
            t(
                "Що ти чуєш: колонки й навушники",
                "What you hear: speakers and headphones",
                "Что ты слышишь: колонки и наушники",
            ),
            !m.settings_open && m.kind == Kind::Output,
        );
        let settings = tab(
            "tab-settings",
            Icon::Tune,
            t("Налаштування", "Settings", "Настройки"),
            t(
                "Вигляд, мова, папки з плагінами, оновлення і вихід із програми",
                "Look, language, plugin folders, updates and quitting",
                "Вид, язык, папки с плагинами, обновления и выход из программы",
            ),
            m.settings_open,
        );
        let show = |kind: Kind| {
            cx.listener(move |desk: &mut Self, _: &ClickEvent, window, cx| {
                desk.rename = None;
                desk.change(cx, |m| m.show_kind(kind));
                desk.settle(window, cx);
            })
        };
        let open_settings = cx.listener(|desk: &mut Self, _: &ClickEvent, window, cx| {
            desk.rename = None;
            desk.change(cx, |m| m.open_settings());
            desk.settle(window, cx);
        });
        let dot = div().absolute().top(px(8.)).right(px(6.)).size(px(6.)).rounded(px(3.)).bg(p.after);
        let has_news = !m.updates.newer().is_empty();

        row()
            .id("top")
            .h(px(s.m.bar))
            .flex_none()
            .pl(px(8.))
            .bg(p.frame)
            .child(input.on_click(show(Kind::Input)).test_support())
            .child(output.on_click(show(Kind::Output)).test_support())
            .child(settings.relative().on_click(open_settings).when(has_news, |d| d.child(dot)).test_support())
            // Windows takes every press here for itself, so this must not lie below a button.
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
            .when(!m.settings_open, |d| d.child(self.device_button(s, cx)))
            .child(self.window_buttons(window, &p))
    }

    fn window_buttons(&self, window: &Window, p: &Palette) -> impl IntoElement + use<> {
        let button = |id: &'static str, icon: Icon, name: &'static str, hint: &'static str, area: WindowControlArea| {
            let close = area == WindowControlArea::Close;
            let (back, ink) = if close { (rgb(0xC42B1C).into(), white()) } else { (p.raised, p.ink) };
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(name)
                .group("caption")
                .flex()
                .items_center()
                .justify_center()
                .w(px(46.))
                .h_full()
                .hover(move |s| s.bg(back))
                .tooltip(tip(hint))
                .window_control_area(area)
                // Windows acts on these itself; the bar must not take the press for a move.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .child(icon.show(p.muted).size(px(10.)).group_hover("caption", move |s| s.text_color(ink)))
        };
        let size = if window.is_maximized() {
            t("Відновити розмір", "Restore", "Восстановить размер")
        } else {
            t("Розгорнути", "Maximize", "Развернуть")
        };
        row()
            .h_full()
            .ml(px(8.))
            .child(button(
                "minimize",
                Icon::WindowMinimize,
                t("Сховати", "Hide", "Скрыть"),
                t(
                    "Сховати вікно в трей. Звук обробляється далі",
                    "Hide the window in the tray. Your sound goes on being processed",
                    "Спрятать окно в трей. Звук обрабатывается дальше",
                ),
                WindowControlArea::Min,
            ))
            .child(button("maximize", Icon::WindowMaximize, size, size, WindowControlArea::Max))
            .child(button(
                "close",
                Icon::WindowClose,
                t("Закрити", "Close", "Закрыть"),
                t(
                    "Сховати вікно в трей. Звук обробляється далі; зовсім вийти можна в налаштуваннях або через значок у треї",
                    "Hide the window in the tray. Your sound goes on being processed; to quit, use the settings or the tray icon",
                    "Спрятать окно в трей. Звук обрабатывается дальше; совсем выйти можно в настройках или через значок в трее",
                ),
                WindowControlArea::Close,
            ))
    }

    fn device_button(&self, s: &Sizes, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        let m = self.core.read(cx);
        let (text, tone) = m.device_status();
        // The rate is of little interest in a narrow window.
        let (name, rate) = match text.rsplit_once(" · ") {
            Some((name, rate)) => (name.to_owned(), (!s.small).then(|| rate.to_owned())),
            None => (text, None),
        };
        let (icon, tint) = match (tone, m.kind) {
            (Tone::Warn, _) => (Icon::Warning, p.warn),
            (_, Kind::Input) => (Icon::Microphone, p.muted),
            (_, Kind::Output) => (Icon::Headphones, p.muted),
        };
        let raised = p.raised;
        let hint = t(
            "Пристрій, звук якого SimpleEQ обробляє зараз. Натисни, щоб вибрати інший або підключити новий",
            "The device whose sound SimpleEQ works on now. Press to choose another one or to connect a new one",
            "Устройство, звук которого SimpleEQ обрабатывает сейчас. Нажми, чтобы выбрать другое или подключить новое",
        );
        let base = row()
            .id("device")
            .role(Role::Button)
            .aria_label(name.clone())
            .h(px(32.))
            .flex_none()
            .max_w(px(if s.small { 236. } else { 320. }))
            .pl(px(10.))
            .pr(px(8.))
            .gap(px(8.))
            .rounded(px(6.))
            .tab_index(0)
            .hover(move |s| s.bg(raised))
            .child(icon.show(tint))
            .child(div().min_w_0().truncate().when(tone != Tone::Normal, |d| d.text_color(p.muted)).child(name))
            .children(rate.map(|r| div().flex_none().text_color(p.faint).child(r)))
            .child(Icon::Down.show(p.faint));
        let choices = m.device_choices();
        if choices.is_empty() || m.side == Side::Devices {
            let kind = m.kind;
            let open = m.side == Side::Devices;
            let toggle = move |m: &mut crate::state::SimpleEq| {
                if open { m.side = Side::Main } else { m.open_devices(kind) }
            };
            return base.tooltip(tip(hint)).on_click(act(&self.core, toggle)).into_any_element();
        }
        let core = self.core.clone();
        Trigger::new(base)
            .hint(hint)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                let m = core.read(cx);
                let kind = m.kind;
                let menu = m.device_choices().into_iter().fold(menu.min_w(px(312.)).max_w(px(312.)), |menu, c| {
                    let id = c.id.clone();
                    let pick = act(&core, move |m| m.choose_device(&id));
                    menu.item(entry(c.name, Some(c.below), c.on).on_click(pick))
                });
                let name = t("Налаштувати пристрої…", "Set up devices…", "Настроить устройства…");
                menu.separator().item(entry(name, None, false).on_click(act(&core, move |m| m.open_devices(kind))))
            })
            .into_any_element()
    }

    // ------------------------------------------------------------ toolbar

    fn tools(&self, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = pal(cx);
        let m = self.core.read(cx);
        let kind = m.kind;
        let on = m.settings[kind].enabled;
        let name = if on {
            t(
                "Вимкнути обробку: звук піде без змін, а всі налаштування лишаться",
                "Turn processing off: the sound passes unchanged, and all settings stay",
                "Выключить обработку: звук пойдёт без изменений, а все настройки останутся",
            )
        } else {
            t(
                "Увімкнути обробку: еквалайзер і плагіни знову працюють",
                "Turn processing on: the equalizer and the plugins work again",
                "Включить обработку: эквалайзер и плагины снова работают",
            )
        };
        let power = icon_button("power", Icon::Power, name, if on { Look::Lit } else { Look::Quiet }, &p)
            .when(!on, |d| d.border(px(1.5)).border_color(p.faint))
            .on_click(act(&self.core, move |m| m.settings[kind].enabled = !on));

        let look = |can: bool| if can { Look::Quiet } else { Look::Disabled };
        let undo = t("Скасувати (Ctrl+Z)", "Undo (Ctrl+Z)", "Отменить (Ctrl+Z)");
        let redo = t("Повторити (Ctrl+Y)", "Redo (Ctrl+Y)", "Повторить (Ctrl+Y)");
        let undo = icon_button("undo", Icon::Undo, undo, look(m.can_undo()), &p)
            .on_click(act(&self.core, |m| m.step_history(true)));
        let redo = icon_button("redo", Icon::Redo, redo, look(m.can_redo()), &p)
            .on_click(act(&self.core, |m| m.step_history(false)));

        let compare = m.compare[kind.i()];
        let compare_name = t("До / після", "Before / after", "До / после");
        let compare = row()
            .id("compare-row")
            .h(px(32.))
            .pl(px(8.))
            .gap(px(10.))
            .rounded(px(6.))
            .whitespace_nowrap()
            .tooltip(tip(t(
                "Показати кольором, що SimpleEQ прибирає і що додає: еквалайзер, Gain і плагіни разом",
                "Colour what SimpleEQ takes away and adds: equalizer, gain and plugins together",
                "Показать цветом, что SimpleEQ убирает и что добавляет: эквалайзер, Gain и плагины вместе",
            )))
            .when(!s.small || !m.hearing(), |d| d.child(compare_name))
            .child(switch("compare", compare, true, compare_name, &p))
            .on_click(act(&self.core, move |m| m.compare[kind.i()] = !compare));

        row()
            .h(px(s.m.tools))
            .flex_none()
            .px(px(12.))
            .gap(px(8.))
            .child(power.test_support())
            .child(self.profile_button(s, cx))
            .child(row().ml(px(4.)).child(undo).child(redo))
            .child(div().flex_1())
            .when(kind == Kind::Input, |d| d.child(self.hearing(s, &p, cx)))
            .when(kind == Kind::Output, |d| d.child(self.headphones_button(&p, cx).test_support()))
            .child(compare.test_support())
    }

    /// Leads to the corrections for headphones. Shows a tick when one is in use.
    fn headphones_button(&self, p: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = self.core.read(cx);
        let (used, open) = (m.headphone().is_some(), m.side == Side::Headphones);
        button("my-headphones", "", true, p)
            .aria_label(t("Корекція навушників", "Headphone correction", "Коррекция наушников"))
            .when(open, |d| d.bg(p.press))
            .tooltip(tip(t(
                "Знайди свою модель, і SimpleEQ вирівняє звук саме для неї",
                "Find your model, and SimpleEQ evens out the sound exactly for it",
                "Найди свою модель, и SimpleEQ выровняет звук именно для неё",
            )))
            .child(Icon::Headphones.show(p.ink))
            .child(t("Корекція навушників", "Headphone correction", "Коррекция наушников"))
            .when(used, |d| d.child(Icon::Check.show(p.after)))
            .on_click(cx.listener(
                move |desk, _, window, cx| {
                    if open { desk.back(window, cx) } else { desk.open_headphones(window, cx) }
                },
            ))
    }

    fn hearing(&self, s: &Sizes, p: &Palette, cx: &App) -> impl IntoElement + use<> {
        let m = self.core.read(cx);
        let (on, after) = (m.hearing(), m.hears_after());
        let name = if on {
            t("Перестати слухати себе", "Stop listening to yourself", "Перестать слушать себя")
        } else {
            t(
                "Послухати себе до і після SimpleEQ. Краще в навушниках, бо з колонками буде свист",
                "Hear yourself before and after SimpleEQ. Use headphones, speakers would howl",
                "Послушать себя до и после SimpleEQ. Лучше в наушниках, с колонками будет свист",
            )
        };
        let core = self.core.clone();
        let names = vec![t("До", "Before", "До"), t("Після", "After", "После")];
        let (now, (low, high)) = (m.hear_db(), HEAR_DB);
        let says = if now == 0.0 {
            t("як є", "as it is", "как есть").to_owned()
        } else if now <= low {
            t("вимк.", "off", "выкл.").to_owned()
        } else {
            db(now).replace(&format!("{}0", t(",", ".", ",")), "")
        };
        let slide = Slide {
            id: "hear-volume".into(),
            name: t("Гучність прослуховування", "Listening volume", "Громкость прослушивания").into(),
            value: (now - low) / (high - low),
            on: true,
            back: p.stage,
            change: set(&self.core, move |m, v| m.set_hear_db(low + v * (high - low))),
        };
        let volume = row()
            .id("hear-volume-row")
            .gap(px(8.))
            .tooltip(tip(t(
                "Гучність прослуховування. Посередині так, як дає мікрофон. Чуєш тільки ти, для інших нічого не міняється",
                "Listening volume. In the middle it is as loud as the microphone. Only you hear it, nothing changes for others",
                "Громкость прослушивания. Посередине так, как даёт микрофон. Слышишь только ты, для других ничего не меняется",
            )))
            .child(div().id("hear-volume-place").w(px(84.)).child(slide).test_support())
            .when(!s.small, |d| d.child(small(says, p.muted).w(px(44.)).whitespace_nowrap()));
        row()
            .gap(px(8.))
            .child(
                icon_button("hear", Icon::Headphones, name, if on { Look::Lit } else { Look::Quiet }, p)
                    .on_click(act(&self.core, |m| m.toggle_hearing())),
            )
            .when(on, |d| {
                let choice = Choice { id: "hear-what", names, chosen: after as usize, on_stage: true, stretch: false };
                let hints = [
                    t(
                        "Чути себе таким, яким дає мікрофон, без SimpleEQ",
                        "Hear yourself as the microphone gives it, without SimpleEQ",
                        "Слышать себя таким, каким даёт микрофон, без SimpleEQ",
                    ),
                    t(
                        "Чути себе після всієї обробки: так тебе почують інші",
                        "Hear yourself after all the processing: this is how others hear you",
                        "Слышать себя после всей обработки: так тебя услышат другие",
                    ),
                ];
                d.child(choice.show_with(p, &hints, move |i, _, cx| {
                    core.update(cx, |m, cx| {
                        m.hear_what(i == 1);
                        cx.notify();
                    })
                }))
                .child(volume)
            })
    }

    fn profile_button(&self, s: &Sizes, cx: &mut Context<Self>) -> AnyElement {
        let p = pal(cx);
        if let Some((field, _)) = &self.rename {
            return div()
                .w(px(s.m.profile))
                .h(px(32.))
                .rounded(px(6.))
                .border_2()
                .border_color(p.ink)
                .child(Input::new(field).appearance(false).h(px(28.)).text_size(px(letters().name)))
                .into_any_element();
        }
        let name = presets::shown(&self.core.read(cx).profile().name);
        let raised = p.hover;
        let hint = t(
            "Профіль: усі налаштування звуку разом. Натисни, щоб вибрати інший, створити новий, зробити копію, імпортувати чи експортувати",
            "A profile: all the sound settings together. Press to choose another, make a new one, duplicate, import or export",
            "Профиль: все настройки звука вместе. Нажми, чтобы выбрать другой, создать новый, сделать копию, импортировать или экспортировать",
        );
        let base = row()
            .id("profile")
            .role(Role::ComboBox)
            .aria_label(name.clone())
            .w(px(s.m.profile))
            .h(px(32.))
            .flex_none()
            .pl(px(12.))
            .pr(px(8.))
            .rounded(px(6.))
            .tab_index(0)
            .map(|d| lifted(d, &p))
            .hover(move |s| s.bg(raised))
            .child(bold(name).flex_1().min_w_0().truncate().text_size(px(letters().name)))
            .child(Icon::Down.show(p.muted));
        let (core, desk) = (self.core.clone(), cx.entity().downgrade());
        Trigger::new(base)
            .hint(hint)
            .dropdown_menu(move |menu, _, cx| profile_menu(menu, &core, &desk, cx))
            .into_any_element()
    }

    fn banner(&self, p: &Palette, cx: &mut App) -> Option<Div> {
        let m = self.core.read(cx);
        let what = m.banner()?;
        let kind = m.kind;
        let working = m.working();
        let (text, name) = match what {
            Banner::Outdated => (
                t(
                    "Частина SimpleEQ всередині Windows застаріла. Онови її.",
                    "The part of SimpleEQ inside Windows is out of date. Update it.",
                    "Часть SimpleEQ внутри Windows устарела. Обнови её.",
                ),
                t("Оновити", "Update", "Обновить"),
            ),
            Banner::NotConnected if kind == Kind::Input => (
                t(
                    "Мікрофон ще не підключено. Налаштовувати вже можна.",
                    "No microphone is connected yet. You can already set it up.",
                    "Микрофон ещё не подключён. Настраивать уже можно.",
                ),
                t("Підключити", "Connect", "Подключить"),
            ),
            Banner::NotConnected => (
                t(
                    "SimpleEQ ще не підключено до звуку. Налаштовувати вже можна.",
                    "SimpleEQ is not connected to your sound yet. You can already set it up.",
                    "SimpleEQ ещё не подключён к звуку. Настраивать уже можно.",
                ),
                t("Підключити", "Connect", "Подключить"),
            ),
            Banner::Off => (
                t(
                    "Обробку вимкнено, звук іде без змін",
                    "Processing is off, the sound passes unchanged",
                    "Обработка выключена, звук идёт без изменений",
                ),
                t("Увімкнути", "Turn on", "Включить"),
            ),
        };
        let click = act(&self.core, move |m| match what {
            Banner::Outdated => m.update_module(),
            Banner::NotConnected => m.open_devices(kind),
            Banner::Off => m.settings[kind].enabled = true,
        });
        Some(
            row()
                .mx(px(12.))
                .mb(px(4.))
                .h(px(40.))
                .flex_none()
                .gap(px(10.))
                .pl(px(12.))
                .pr(px(4.))
                .rounded(px(6.))
                .bg(p.frame)
                .when(what == Banner::Outdated, |d| d.child(Icon::Warning.show(p.warn)))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .map(|d| {
                    if working && what != Banner::Off {
                        d.child(div().px(px(12.)).child(Spinner::new()))
                    } else {
                        d.child(primary("banner", name, true, p).on_click(click))
                    }
                }),
        )
    }

    // -------------------------------------------------------- points below

    fn deck(&self, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = pal(cx);
        let m = self.core.read(cx);
        let on = m.settings[m.kind].enabled;
        let bands = m.profile().bands.clone();
        let chosen = bands.iter().position(|b| Some(b.slot) == m.graph.selected);
        let n = bands.len();
        let deck = row().h(px(s.m.deck)).flex_none().items_start().bg(p.frame);
        if n == 0 {
            let one = button("one-point", t("Одна точка", "One point", "Одна точка"), true, &p)
                .tooltip(tip(t(
                    "Ставить на графік одну точку. Тягни її вгору, щоб додати звуку на цій частоті, або вниз, щоб прибрати",
                    "Puts one point on the graph. Drag it up to add sound at that frequency, or down to take some away",
                    "Ставит на график одну точку. Тяни её вверх, чтобы добавить звука на этой частоте, или вниз, чтобы убрать",
                )))
                .on_click(act(&self.core, |m| m.add_point()));
            let ten = button("ten-points", t("10 смуг одразу", "Ten bands at once", "10 полос сразу"), true, &p)
                .tooltip(tip(t(
                    "Десять крутилок від басу до верхів",
                    "Ten dials from bass to treble",
                    "Десять крутилок от баса до верхов",
                )))
                .on_click(act(&self.core, |m| m.add_ten_points()));
            return deck.items_center().pl(px(16.)).gap(px(8.)).child(one).child(ten);
        }

        // All cards shrink together. When that is not enough, an arrow leads to the next group.
        let room = s.width - s.m.side - 12. - if chosen.is_some() { s.m.detail } else { 0. };
        let add = if n < MAX_BANDS { 52. } else { 0. };
        let mut width = s.m.card.min(((room - add) / n as f32).floor());
        let (mut first, mut shown) = (0, n);
        let paged = width < 52.;
        if paged {
            let room = room - 40. - add;
            shown = ((room / 52.) as usize).clamp(1, n);
            width = (room / shown as f32).floor();
            first = (chosen.unwrap_or(0) / shown * shown).min(n - shown);
        }
        let cards = (first..first + shown).map(|i| self.card(i, &bands[i], chosen == Some(i), on, width, s, &p));
        let mut strip = row().flex_1().min_w_0().h_full().items_start().pl(px(12.)).children(cards);
        let raised = p.raised;
        let side = |id: &'static str, icon: Icon, name: &'static str| {
            row()
                .id(id)
                .role(Role::Button)
                .aria_label(name)
                .tab_index(0)
                .w(px(if id == "add-point" { 44. } else { 36. }))
                .h(px(s.m.deck - 8.))
                .flex_none()
                .justify_center()
                .rounded_b(px(10.))
                .hover(move |s| s.bg(raised.opacity(0.55)))
                .tooltip(tip(name))
                .child(icon.show(p.muted))
        };
        if paged {
            let next = if first + shown < n { first + shown } else { 0 };
            let slot = bands[next].slot;
            let icon = if next > 0 { Icon::Right } else { Icon::Back };
            strip = strip.child(
                side("more-points", icon, t("Інші точки", "Other points", "Другие точки"))
                    .on_click(act(&self.core, move |m| m.graph.selected = Some(slot))),
            );
        }
        if n < MAX_BANDS {
            let name = t(
                "Додати точку. Або двічі клацни на графіку",
                "Add a point. Or double-click on the graph",
                "Добавить точку. Или дважды щёлкни на графике",
            );
            let add = side("add-point", Icon::Plus, name).ml(px(4.)).on_click(act(&self.core, |m| m.add_point()));
            strip = strip.child(add.test_support());
        }
        deck.child(strip).children(chosen.map(|i| self.detail(i, &bands[i], s, &p)))
    }

    #[allow(clippy::too_many_arguments)]
    fn card(
        &self,
        i: usize,
        b: &Band,
        chosen: bool,
        on: bool,
        width: f32,
        s: &Sizes,
        p: &Palette,
    ) -> impl IntoElement + use<> {
        let slot = b.slot;
        let live = on && b.enabled;
        let ink = if live { p.ink } else { p.faint };
        let tight = width < 74.;
        let with = |f: fn(&mut Band, f32)| {
            set(&self.core, move |m, v| {
                m.graph.selected = Some(slot);
                if let Some(b) = m.profile_mut().bands.iter_mut().find(|b| b.slot == slot) {
                    f(b, v);
                }
            })
        };
        let badge =
            row()
                .size(px(22.))
                .flex_none()
                .justify_center()
                .rounded(px(11.))
                .text_size(px(letters().small))
                .font_weight(FontWeight::SEMIBOLD)
                .map(|d| {
                    if chosen && live { d.bg(p.accent).text_color(p.on_accent) } else { d.bg(ink).text_color(p.on_ink) }
                })
                .child((i + 1).to_string());
        let (hover, bright) = (p.hover, p.ink);
        let name = t("Увімкнути або вимкнути точку", "Turn the point on or off", "Включить или выключить точку");
        let power = row()
            .id(("point-power", slot))
            .role(Role::Switch)
            .aria_label(name)
            .group("point-power")
            .tab_index(0)
            .size(px(24.))
            .justify_center()
            .rounded(px(6.))
            .hover(move |s| s.bg(hover))
            .tooltip(tip(name))
            .on_click({
                let core = self.core.clone();
                move |_, _, cx| {
                    cx.stop_propagation();
                    core.update(cx, |m, cx| {
                        if let Some(b) = m.profile_mut().bands.iter_mut().find(|b| b.slot == slot) {
                            b.enabled = !b.enabled;
                        }
                        cx.notify();
                    })
                }
            })
            .child(
                Icon::Power
                    .show(if b.enabled { p.faint } else { p.ink })
                    .size(px(14.))
                    .group_hover("point-power", move |s| s.text_color(bright)),
            );

        let (dial, first) = if b.kind.uses_gain() {
            let dial = Dial {
                id: ("point-dial", slot).into(),
                name: "Gain".into(),
                value: b.gain_db,
                limit: GAIN_RANGE_DB,
                shown: 15.,
                size: if tight { 42. } else { 50. },
                on: live,
                from_left: false,
                reset: 0.,
                step: 0.5,
                change: with(|b, v| b.gain_db = v),
            };
            let text = if tight { num_only(b.gain_db) } else { db(b.gain_db) };
            let number = Number {
                id: ("point-gain", slot).into(),
                name: "Gain".into(),
                value: b.gain_db,
                text,
                range: -GAIN_RANGE_DB..=GAIN_RANGE_DB,
                speed: 0.05,
                share: false,
                parse: i18n::parse_number,
                change: with(|b, v| b.gain_db = (v * 10.).round() / 10.),
                size: letters().body,
                width: width - 8.,
                color: ink,
                strong: true,
                boxed: false,
            };
            (dial.into_any_element(), number.into_any_element())
        } else {
            let picture = Icon::Filter(b.kind).show(ink).size(px(if tight { 28. } else { 34. }));
            let name = bold(kind_name(b.kind)).text_color(ink).max_w(px(width - 6.)).truncate();
            (picture.into_any_element(), name.into_any_element())
        };
        let freq = Number {
            id: ("point-freq", slot).into(),
            name: t("Частота", "Frequency", "Частота").into(),
            value: b.freq,
            text: hz(b.freq),
            range: graph::LO..=graph::HI,
            speed: 0.008,
            share: true,
            parse: i18n::parse_number,
            change: with(|b, v| b.freq = v),
            size: if tight { letters().scale } else { letters().small },
            width: width - 4.,
            color: if live { p.muted } else { p.faint },
            strong: false,
            boxed: false,
        };
        let gain_hint = t(
            "Скільки додати чи прибрати на цій частоті, у децибелах. Тягни вгору чи вниз, крути коліщатком або клацни двічі на числі й впиши. Подвійний клік на крутилці повертає нуль",
            "How much is added or taken away at this frequency, in decibels. Drag up or down, scroll, or double-click the number and type. A double click on the dial gives zero",
            "Сколько добавить или убрать на этой частоте, в децибелах. Тяни вверх или вниз, крути колёсиком или щёлкни дважды по числу и впиши. Двойной щелчок по крутилке возвращает ноль",
        );
        let kind_hint = t(
            "Ця точка нічого не додає, а зрізає чи пропускає частину звуку. Який саме вид, видно праворуч, коли точку вибрано",
            "This point adds nothing: it cuts or passes a part of the sound. Which kind it is shows on the right when the point is chosen",
            "Эта точка ничего не добавляет, а срезает или пропускает часть звука. Какой именно вид, видно справа, когда точка выбрана",
        );
        let freq_hint = t(
            "На якій частоті стоїть точка. Малі числа це бас, великі це верхи. Тягни вгору чи вниз або клацни двічі й впиши",
            "The frequency the point stands at. Small numbers are bass, large ones treble. Drag up or down, or double-click and type",
            "На какой частоте стоит точка. Малые числа это бас, большие это верха. Тяни вверх или вниз или щёлкни дважды и впиши",
        );
        let raised = p.raised;
        column()
            .id(("card", slot))
            .aria_label(format!("{} {}", t("Точка", "Point", "Точка"), i + 1))
            .items_center()
            .w(px(width))
            .h(px(s.m.deck - 8.))
            .flex_none()
            .pt(px(8.))
            .px(px(if tight { 3. } else { 6. }))
            .rounded_b(px(10.))
            .map(|d| if chosen { d.bg(p.stage) } else { d.hover(move |s| s.bg(raised.opacity(0.55))) })
            .on_click(act(&self.core, move |m| m.graph.selected = Some(slot)))
            .child(row().w_full().h(px(24.)).justify_between().px(px(1.)).child(badge).child(power))
            .child(
                row()
                    .id(("point-dial-hint", slot))
                    .h(px(52.))
                    .mt(px(2.))
                    .mb(px(3.))
                    .justify_center()
                    .tooltip(tip(if b.kind.uses_gain() { gain_hint } else { kind_hint }))
                    .child(dial),
            )
            .child(first)
            .child(div().id(("point-freq-hint", slot)).tooltip(tip(freq_hint)).child(freq))
    }

    /// Type and width of the chosen point.
    fn detail(&self, i: usize, b: &Band, s: &Sizes, p: &Palette) -> impl IntoElement + use<> {
        let slot = b.slot;
        let with = |f: fn(&mut Band, f32)| {
            set(&self.core, move |m, v| {
                if let Some(b) = m.profile_mut().bands.iter_mut().find(|b| b.slot == slot) {
                    f(b, v);
                }
            })
        };
        let hover = p.hover;
        let kind = b.kind;
        let (left, right) = if s.small { (14., 12.) } else { (20., 16.) };
        let hint = t(
            "Вид точки. Дзвін піднімає чи опускає звук довкола однієї частоти. Полиця: усе нижче або вище за неї. Зріз прибирає все нижче або вище.",
            "The kind of point. A bell raises or lowers the sound around one frequency. A shelf: everything below or above it. A cut removes everything below or above.",
            "Вид точки. Колокол поднимает или опускает звук вокруг одной частоты. Полка: всё ниже или выше неё. Срез убирает всё ниже или выше.",
        );
        let pick = row()
            .id("point-kind")
            .role(Role::ComboBox)
            .aria_label(kind_name(kind))
            .tab_index(0)
            // The menu puts a box around it that does not stretch.
            .w(px(s.m.detail - left - right - 36.))
            .h(px(32.))
            .pl(px(10.))
            .pr(px(8.))
            .gap(px(10.))
            .rounded(px(6.))
            .bg(p.raised)
            .hover(move |s| s.bg(hover))
            .child(bold(format!("{}.", i + 1)).flex_none())
            .child(Icon::Filter(kind).show(p.ink))
            .child(bold(kind_name(kind)).flex_1().min_w_0().truncate())
            .child(Icon::Down.show(p.muted));
        let core = self.core.clone();
        let menu = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            graph::kinds(kind).into_iter().fold(menu.min_w(px(220.)), |menu, k| {
                let choose = act(&core, move |m| {
                    if let Some(b) = m.profile_mut().bands.iter_mut().find(|b| b.slot == slot) {
                        b.kind = k;
                    }
                });
                let item = PopupMenuItem::element(move |_, cx| {
                    let p = pal(cx);
                    let name = if k == kind { bold(kind_name(k)) } else { div().child(kind_name(k)) };
                    row()
                        .w_full()
                        .h(px(30.))
                        .gap(px(10.))
                        .text_size(px(letters().body))
                        .child(Icon::Filter(k).show(p.ink))
                        .child(name.flex_1())
                        .when(k == kind, |d| d.child(Icon::Check.show(p.ink)))
                });
                menu.item(item.accessibility_label(kind_name(k)).on_click(choose))
            })
        };
        let trash = t("Видалити точку (Delete)", "Delete point (Delete)", "Удалить точку (Delete)");
        let trash = icon_button("remove-point", Icon::Trash, trash, Look::Quiet, p)
            .on_click(act(&self.core, |m| m.remove_point()));

        let width_name = t("Ширина", "Width", "Ширина");
        let slide = Slide {
            id: "point-width".into(),
            name: width_name.into(),
            value: graph::width_of(b.q),
            on: true,
            back: p.frame,
            change: with(|b, v| b.q = graph::q_of(v)),
        };
        let q = Number {
            id: "point-q".into(),
            name: "Q".into(),
            value: b.q,
            text: format!("Q {}", num(b.q, 2)),
            range: MIN_Q..=MAX_Q,
            speed: 0.012,
            share: true,
            parse: i18n::parse_number,
            change: with(|b, v| b.q = v),
            size: letters().body,
            width: 66.,
            color: p.ink,
            strong: false,
            boxed: true,
        };
        let label = |text: &'static str| div().w(px(62.)).flex_none().text_color(p.muted).child(text);
        let line = || row().h(px(32.)).w_full().gap(px(12.));
        column()
            .w(px(s.m.detail))
            .flex_none()
            .pt(px(12.))
            .pl(px(left))
            .pr(px(right))
            .gap(px(8.))
            .child(row().w_full().gap(px(4.)).child(Trigger::new(pick).hint(hint).dropdown_menu(menu)).child(trash))
            .child(line().id("point-width-hint").tooltip(tip(t(
                "Наскільки широко точка діє довкола своєї частоти. Повзунок праворуч: ширше й м'якше, ліворуч: вузько, як голка. Q це те саме числом: що більше Q, то вужче",
                "How widely the point works around its frequency. Slider to the right: wider and gentler, to the left: narrow like a needle. Q is the same as a number: the larger Q, the narrower",
                "Насколько широко точка действует вокруг своей частоты. Ползунок вправо: шире и мягче, влево: узко, как игла. Q это то же числом: чем больше Q, тем уже",
            ))).child(label(width_name)).child(slide).child(q))
    }

    // --------------------------------------------------------- side column

    fn side(&self, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let side = self.core.read(cx).side;
        let page = match side {
            Side::Main => self.main_side(s, cx).into_any_element(),
            Side::Picker => self.picker(s, cx).into_any_element(),
            Side::Headphones => self.headphones(s, cx).into_any_element(),
            Side::Devices => self.devices(s, cx).into_any_element(),
        };
        column().w(px(s.m.side)).h_full().flex_none().min_h_0().px(px(s.m.pad)).bg(pal(cx).frame).child(page)
    }

    fn main_side(&self, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = pal(cx);
        let m = self.core.read(cx);
        let kind = m.kind;
        let on = m.settings[kind].enabled;
        let profile = m.profile();
        let gain = profile.preamp_db;
        let set_gain = || set(&self.core, |m, v| m.profile_mut().preamp_db = (v * 10.).round() / 10.);
        let dial = Dial {
            id: "gain".into(),
            name: "Gain".into(),
            value: gain,
            limit: GAIN_RANGE_DB,
            shown: GAIN_RANGE_DB,
            size: s.m.dial,
            on,
            from_left: false,
            reset: 0.,
            step: 0.5,
            change: set_gain(),
        };
        let number = Number {
            id: "gain-number".into(),
            name: "Gain".into(),
            value: gain,
            text: db(gain),
            range: -GAIN_RANGE_DB..=GAIN_RANGE_DB,
            speed: 0.05,
            share: false,
            parse: i18n::parse_number,
            change: set_gain(),
            size: letters().gain,
            width: 110.,
            color: p.ink,
            strong: true,
            boxed: false,
        };
        let height = s.m.dial + if s.low { 38. } else { 54. };
        let level = row()
            .items_start()
            .justify_between()
            .flex_none()
            .pt(px(if s.low { 10. } else { 14. }))
            .pb(px(if s.low { 8. } else { 14. }))
            .child(
                column()
                    .w(px(120.))
                    .items_center()
                    .child(small("Gain", p.muted))
                    .child(
                        div()
                            .id("gain-hint")
                            .mt(px(6.))
                            .tooltip(tip(t(
                                "Загальна гучність. Тягни вгору або крути коліщатком, подвійний клік поверне нуль",
                                "Overall level. Drag up or scroll, double-click for zero",
                                "Общая громкость. Тяни вверх или крути колёсиком, двойной щелчок вернёт ноль",
                            )))
                            .child(dial),
                    )
                    .child(
                        div()
                            .id("gain-number-hint")
                            .mt(px(2.))
                            .tooltip(tip(t(
                                "Загальна гучність числом, у децибелах. Тягни вгору чи вниз або клацни двічі й впиши",
                                "The overall level as a number, in decibels. Drag up or down, or double-click and type",
                                "Общая громкость числом, в децибелах. Тяни вверх или вниз или щёлкни дважды и впиши",
                            )))
                            .child(number),
                    ),
            )
            .child(
                div()
                    .id("levels-hint")
                    .h(px(height))
                    .tooltip(tip(t(
                        "Гучність звуку до SimpleEQ і після нього, лівий і правий канал. Якщо «Після» впирається у верх, звук хрипітиме: зменш Gain",
                        "How loud the sound is before SimpleEQ and after it, left and right channel. If After hits the top the sound will crackle: turn Gain down",
                        "Громкость звука до SimpleEQ и после него, левый и правый канал. Если «После» упирается в верх, звук будет хрипеть: уменьши Gain",
                    )))
                    .child(self.levels.clone()),
            );

        column()
            .size_full()
            .min_h_0()
            .child(level)
            .child(line(&p))
            // In a small window there is not room for everything at once.
            .child(div().flex_1().min_h_0().mx(px(-s.m.pad)).child(
                column().id("side-scroll").size_full().px(px(s.m.pad)).child(self.chain(s, cx)).overflow_y_scrollbar(),
            ))
            .child(self.status(s, cx))
    }

    fn chain(&self, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = pal(cx);
        let m = self.core.read(cx);
        let list = m.profile().plugins.clone();
        let add = t("Додати плагін", "Add a plugin", "Добавить плагин");
        let open = cx.listener(|desk: &mut Self, _: &ClickEvent, window, cx| desk.open_picker(window, cx));
        let head = row().h(px(if s.low { 40. } else { 44. })).flex_none().justify_between().mr(px(-8.)).child(bold(t(
            "Плагіни",
            "Plugins",
            "Плагины",
        )));
        let body = column().flex_none().pb(px(12.));
        if list.is_empty() {
            let text = t(
                "Тут стоять VST2 і VST3. Звук іде через них згори вниз, після еквалайзера.",
                "VST2 and VST3 effects go here. Sound passes through them top to bottom, after the equalizer.",
                "Здесь стоят VST2 и VST3. Звук идёт через них сверху вниз, после эквалайзера.",
            );
            let add = button("add-plugin", add, true, &p).on_click(open);
            return body.child(head).child(small(text, p.muted)).child(row().mt(px(14.)).child(add.test_support()));
        }
        let n = list.len();
        let plugin_switch = t(
            "Увімкнути або вимкнути цей плагін. Вимкнений лишається у списку зі своїми налаштуваннями",
            "Switch this plugin on or off. Switched off it stays in the list with its settings",
            "Включить или выключить этот плагин. Выключенный остаётся в списке со своими настройками",
        );
        let more_name = t(
            "Ще: пересунути вище чи нижче, скинути налаштування, прибрати",
            "More: move up or down, reset its settings, remove",
            "Ещё: передвинуть выше или ниже, сбросить настройки, убрать",
        );
        let order = t(
            "Звук іде через плагіни згори вниз. Перетягни рядок, щоб змінити порядок",
            "Sound passes through the plugins top to bottom. Drag a row to change the order",
            "Звук идёт через плагины сверху вниз. Перетащи строку, чтобы изменить порядок",
        );
        let rows = list.into_iter().enumerate().map(|(i, e)| {
            let id = e.id;
            let error = m.plugin_error(id).cloned();
            let format = format_name(e.format);
            let below = match &error {
                Some(e) => small(e.clone(), p.bad),
                None if e.vendor.is_empty() => small(format, p.muted),
                None => small(format!("{format}, {}", e.vendor), p.muted),
            };
            let name = bold(e.name.clone()).when(!e.enabled, |d| d.text_color(p.muted));
            let toggle = switch(("plugin", id), e.enabled, true, e.name.clone(), &p)
                .tooltip(tip(plugin_switch))
                .on_click(act(&self.core, move |m| {
                    if let Some(e) = m.profile_mut().plugins.iter_mut().find(|e| e.id == id) {
                        e.enabled = !e.enabled;
                    }
                }));
            let look = if m.has_editor(id) { Look::Quiet } else { Look::Disabled };
            let window_name = t("Відкрити вікно плагіна", "Open the plugin window", "Открыть окно плагина");
            let window = icon_button(("plugin-window", id), Icon::Window, window_name, look, &p)
                .on_click(act(&self.core, move |m| m.ask_plugin(id, Job::Editor)));
            let more = Trigger::new(icon_button(("plugin-more", id), Icon::More, more_name, Look::Quiet, &p));
            let (core, failed) = (self.core.clone(), error.is_some());
            let more = more.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let item = |name: &'static str, can: bool, f: Box<dyn Fn(&mut crate::state::SimpleEq)>| {
                    PopupMenuItem::new(name).disabled(!can).on_click(act(&core, f))
                };
                let menu = menu.min_w(px(190.));
                let menu = if failed {
                    let name = t("Спробувати ще раз", "Try again", "Попробовать ещё раз");
                    menu.item(item(name, true, Box::new(move |m| m.ask_plugin(id, Job::Retry))))
                } else {
                    menu
                };
                let up = Box::new(move |m: &mut crate::state::SimpleEq| m.move_plugin(i, i.saturating_sub(1)));
                let down = Box::new(move |m: &mut crate::state::SimpleEq| m.move_plugin(i, i + 1));
                menu.item(item(t("Вище", "Move up", "Выше"), i > 0, up))
                    .item(item(t("Нижче", "Move down", "Ниже"), i + 1 < n, down))
                    .item(item(
                        t("Скинути налаштування", "Reset settings", "Сбросить настройки"),
                        true,
                        Box::new(move |m| m.ask_plugin(id, Job::Reset)),
                    ))
                    .separator()
                    .item(item(t("Прибрати", "Remove", "Убрать"), true, Box::new(move |m| m.remove_plugin(id))))
            });
            let raised = p.raised;
            let core = self.core.clone();
            row()
                .id(("plugin-row", id))
                .h(px(if s.low { 44. } else { 48. }))
                .flex_none()
                .gap(px(12.))
                .mx(px(-8.))
                .pl(px(8.))
                .rounded(px(6.))
                .hover(move |s| s.bg(raised))
                .on_drag(Carried { index: i, name: e.name.clone() }, |carried, _, _, cx| cx.new(|_| carried.clone()))
                .drag_over::<Carried>(move |s, _, _, _| s.bg(raised))
                .on_drop(move |carried: &Carried, _, cx| {
                    let from = carried.index;
                    core.update(cx, |m, cx| {
                        m.move_plugin(from, i);
                        cx.notify();
                    })
                })
                .tooltip(tip(error.unwrap_or_else(|| order.into())))
                .child(toggle)
                .child(two_lines(name, below))
                .child(row().flex_none().child(window).child(more))
        });
        let rows: Vec<_> = rows.collect();
        body.child(head.child(icon_button("add-plugin", Icon::Plus, add, Look::Quiet, &p).on_click(open)))
            .child(column().children(rows))
    }

    fn status(&self, s: &Sizes, cx: &App) -> impl IntoElement + use<> {
        let p = pal(cx);
        let cost = self.core.read(cx).cost();
        let color = if cost.as_ref().is_some_and(|c| c.1) { p.warn } else { p.faint };
        let parts: Vec<String> = cost.iter().flat_map(|c| c.0.split(" · ")).map(capital).collect();
        row()
            .h(px(if s.low { 32. } else { 36. }))
            .flex_none()
            .justify_between()
            .mx(px(-s.m.pad))
            .px(px(s.m.pad))
            .border_t_1()
            .border_color(p.line)
            .children(parts.into_iter().enumerate().map(|(i, part)| {
                let hint = if i == 0 {
                    t(
                        "На скільки пізніше звук виходить із SimpleEQ. Її додають деякі плагіни",
                        "How much later the sound leaves SimpleEQ. Some plugins add to it",
                        "На сколько позже звук выходит из SimpleEQ. Её добавляют некоторые плагины",
                    )
                } else {
                    t(
                        "Яку частку свого часу SimpleEQ витрачає на обробку звуку. Що ближче до 100%, то більший ризик, що звук заїкатиметься: тоді вимкни найважчий плагін",
                        "The share of its time SimpleEQ spends on the sound. The nearer to 100%, the more likely the sound stutters: then switch off the heaviest plugin",
                        "Какую долю своего времени SimpleEQ тратит на обработку звука. Чем ближе к 100%, тем выше риск, что звук будет заикаться: тогда выключи самый тяжёлый плагин",
                    )
                };
                small(part, color).id(("status", i)).tooltip(tip(hint))
            }))
    }

    // ---------------------------------------------------------- side pages

    fn page_head(&self, title: &'static str, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let back = icon_button("back", Icon::Back, t("Назад", "Back", "Назад"), Look::Quiet, p)
            .on_click(cx.listener(|desk, _, window, cx| desk.back(window, cx)));
        row()
            .h(px(52.))
            .flex_none()
            .gap(px(8.))
            .ml(px(-8.))
            .child(back)
            .child(bold(title).text_size(px(letters().name)))
    }

    fn search_field(&self, p: &Palette) -> impl IntoElement + use<> {
        row()
            .h(px(32.))
            .flex_none()
            .pl(px(10.))
            .rounded(px(6.))
            .bg(p.stage)
            .border_1()
            .border_color(p.edge)
            .child(Icon::Search.show(p.muted))
            .child(div().flex_1().min_w_0().child(Input::new(&self.search).id("search").appearance(false).h(px(30.))))
    }

    fn foot(&self, s: &Sizes, p: &Palette) -> Div {
        column()
            .flex_none()
            .gap(px(12.))
            .mx(px(-s.m.pad))
            .px(px(s.m.pad))
            .pt(px(12.))
            .pb(px(16.))
            .border_t_1()
            .border_color(p.line)
    }

    fn picker(&self, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = pal(cx);
        let page = column().size_full().min_h_0().child(self.page_head(
            t("Додати плагін", "Add a plugin", "Добавить плагин"),
            &p,
            cx,
        ));
        let scan = self.core.update(cx, |m, _| m.scan());
        let Some(scan) = scan else { return page.child(self.ask_for_folder(&p, cx)) };
        let found = self.core.update(cx, |m, _| m.found_plugins());
        let failed = scan.failed.lock().unwrap().clone();
        let none_at_all = scan.found.lock().unwrap().is_empty();
        let busy = scan.busy();
        let progress = busy.then(|| {
            let (done, total) = (
                scan.done.load(std::sync::atomic::Ordering::Relaxed),
                scan.total.load(std::sync::atomic::Ordering::Relaxed),
            );
            let text = t("Перевіряю плагіни", "Checking plugins", "Проверяю плагины");
            row().gap(px(8.)).child(Spinner::new()).child(small(format!("{text} {done}/{total}"), p.muted))
        });
        let nothing = (found.is_empty() && !busy).then(|| {
            let text = if none_at_all {
                t(
                    "У вибраній папці плагінів VST2 чи VST3 немає. Додай іншу.",
                    "There are no VST2 or VST3 plugins in the chosen folder. Add another one.",
                    "В выбранной папке плагинов VST2 или VST3 нет. Добавь другую.",
                )
            } else {
                t("Нічого не знайдено", "Nothing found", "Ничего не найдено")
            };
            small(text, p.muted)
        });
        let rows: Vec<_> = found
            .into_iter()
            .enumerate()
            .map(|(i, plugin)| {
                let format = format_name(plugin.format);
                let below =
                    if plugin.vendor.is_empty() { format.into() } else { format!("{format}, {}", plugin.vendor) };
                list_row(("found", i), bold(plugin.name.clone()), small(below, p.muted), &p)
                    .aria_label(plugin.name.clone())
                    .child(Icon::Plus.show(transparent_black()).group_hover("row", {
                        let ink = p.muted;
                        move |s| s.text_color(ink)
                    }))
                    .tooltip(tip(t(
                        "Додати цей плагін у кінець списку. Звук піде через нього одразу",
                        "Add this plugin to the end of the list. The sound passes through it at once",
                        "Добавить этот плагин в конец списка. Звук пойдёт через него сразу",
                    )))
                    .on_click(cx.listener(move |desk, _, window, cx| {
                        desk.change(cx, |m| m.add_plugin(&plugin));
                        desk.settle(window, cx);
                    }))
            })
            .collect();
        let add = button("add-folder", t("Додати папку…", "Add a folder…", "Добавить папку…"), true, &p)
            .tooltip(tip(t(
                "Ще одна папка, у якій SimpleEQ шукатиме плагіни",
                "One more folder for SimpleEQ to look for plugins in",
                "Ещё одна папка, в которой SimpleEQ будет искать плагины",
            )))
            .on_click(self.choose_folder());
        let again = button("scan", t("Оновити", "Rescan", "Обновить"), !busy, &p)
            .tooltip(tip(t(
                "Переглянути папки ще раз, наприклад після встановлення нового плагіна",
                "Look through the folders again, after installing a new plugin for example",
                "Просмотреть папки ещё раз, например после установки нового плагина",
            )))
            .when(!busy, |d| d.on_click(act(&self.core, |m| m.scan_again())));
        let failed = (!failed.is_empty()).then(|| {
            let text = t("Не запустилося плагінів:", "Plugins that did not start:", "Не запустилось плагинов:");
            small(format!("{text} {}", failed.len()), p.muted).id("failed").tooltip(tip(failed.join("\n")))
        });
        page.child(self.search_field(&p))
            .children(progress.map(|d| d.mt(px(12.))))
            .children(nothing.map(|d| d.mt(px(12.))))
            .child(scroll_list("found", rows))
            .child(self.foot(s, &p).children(failed).child(row().gap(px(8.)).child(add).child(again)))
    }

    pub fn choose_folder(&self) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let core = self.core.clone();
        move |_, _, cx| {
            if no_dialogs() {
                return;
            }
            let core = core.clone();
            cx.spawn(async move |cx| {
                if let Some(folder) = rfd::AsyncFileDialog::new().pick_folder().await {
                    core.update(cx, |m, cx| {
                        m.add_folders(vec![folder.path().into()]);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    /// Shown until the user has said where their plugins are.
    fn ask_for_folder(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let usual = self.core.update(cx, |m, _| m.usual_folders());
        let choose = primary("choose-folder", t("Вибрати папку…", "Choose a folder…", "Выбрать папку…"), true, p)
            .on_click(self.choose_folder());
        let page = column()
            .gap(px(12.))
            .child(bold(t("Де лежать твої плагіни?", "Where are your plugins?", "Где лежат твои плагины?")))
            .child(small(
                t(
                    "Вибери папку, куди встановлено VST2 або VST3. SimpleEQ шукатиме тільки в ній і в папках усередині.",
                    "Choose the folder your VST2 or VST3 plugins are installed in. SimpleEQ looks only there and in the folders inside it.",
                    "Выбери папку, куда установлены VST2 или VST3. SimpleEQ будет искать только в ней и в папках внутри.",
                ),
                p.muted,
            ))
            .child(row().child(choose));
        if usual.is_empty() {
            return page;
        }
        let names: Vec<_> = usual.iter().map(|d| small(d.display().to_string(), p.ink)).collect();
        page.child(line(p).my(px(8.)))
            .child(small(
                t(
                    "Не знаєш, де вони? Зазвичай плагіни встановлюються сюди:",
                    "Not sure? Plugins are usually installed here:",
                    "Не знаешь, где они? Обычно плагины устанавливаются сюда:",
                ),
                p.muted,
            ))
            .children(names)
            .child(
                row().child(
                    button(
                        "usual-folders",
                        t("Шукати в цих папках", "Look in these folders", "Искать в этих папках"),
                        true,
                        p,
                    )
                    .on_click(act(&self.core, move |m| m.add_folders(usual.clone()))),
                ),
            )
    }

    fn headphones(&self, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = pal(cx);
        let text = self.core.read(cx).search.clone();
        let found = headphones::search(&text, 40);
        let note = if text.trim().is_empty() {
            Some(t(
                "Впиши свою модель. SimpleEQ додасть профіль, який вирівнює звук саме цих навушників.",
                "Type your model. SimpleEQ adds a profile that evens out the sound of exactly these headphones.",
                "Впиши свою модель. SimpleEQ добавит профиль, который выравнивает звук именно этих наушников.",
            ))
        } else {
            found.is_empty().then(|| {
                t(
                    "Такої моделі немає. Спробуй коротше, наприклад лише номер.",
                    "There is no such model. Try something shorter, for example only the number.",
                    "Такой модели нет. Попробуй короче, например только номер.",
                )
            })
        };
        let used = self.core.read(cx).headphone();
        let rows: Vec<_> = found
            .into_iter()
            .enumerate()
            .map(|(i, h)| {
                let on = used == Some(h.name);
                let source = format!("{} {}", t("Виміряв", "Measured by", "Измерил"), h.source);
                list_row(("headphone", i), bold(h.name), small(source, p.muted), &p)
                    .aria_label(h.name)
                    .when(on, |d| d.child(Icon::Check.show(p.after)))
                    .tooltip(tip(t(
                        "Додати профіль, який вирівнює звук цієї моделі, і перейти на нього. Старі профілі лишаються",
                        "Add a profile that evens out the sound of this model, and switch to it. Your other profiles stay",
                        "Добавить профиль, который выравнивает звук этой модели, и перейти на него. Старые профили остаются",
                    )))
                    .on_click(act(&self.core, move |m| m.add_headphone(&h)))
            })
            .collect();
        let source =
            t("Моделей: {}. Дані проєкту AutoEq", "{} models, data from AutoEq", "Моделей: {}. Данные проекта AutoEq");
        column()
            .size_full()
            .min_h_0()
            .child(self.page_head(t("Корекція навушників", "Headphone correction", "Коррекция наушников"), &p, cx))
            .child(self.search_field(&p))
            .children(note.map(|n| {
                let speakers = t(
                    "Колонок тут немає: їхній звук залежить від кімнати.",
                    "There are no speakers here: their sound depends on the room.",
                    "Колонок здесь нет: их звук зависит от комнаты.",
                );
                column().mt(px(12.)).gap(px(10.)).child(small(n, p.muted)).child(small(speakers, p.muted))
            }))
            .child(scroll_list("headphones", rows))
            .child(self.foot(s, &p).child(small(source.replace("{}", &headphones::count().to_string()), p.faint)))
    }

    fn devices(&self, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = pal(cx);
        let page = column().size_full().min_h_0().child(self.page_head(
            t("Де працює SimpleEQ", "Where SimpleEQ works", "Где работает SimpleEQ"),
            &p,
            cx,
        ));
        let m = self.core.read(cx);
        let rows = match m.device_rows() {
            Ok(rows) => rows,
            Err(e) => {
                let text = t(
                    "Не вдалося прочитати список пристроїв:",
                    "Could not read the device list:",
                    "Не удалось прочитать список устройств:",
                );
                let again = t("Спробувати ще раз", "Try again", "Попробовать ещё раз");
                return page.child(small(format!("{text} {e}"), p.muted)).child(
                    row()
                        .mt(px(12.))
                        .child(button("again", again, true, &p).on_click(act(&self.core, |m| m.refresh_devices()))),
                );
            }
        };
        let (title, none) = match m.kind {
            Kind::Output => (
                t("Колонки й навушники", "Speakers and headphones", "Колонки и наушники"),
                t(
                    "Немає жодних колонок чи навушників",
                    "There are no speakers or headphones",
                    "Нет ни одних колонок или наушников",
                ),
            ),
            Kind::Input => (
                t("Мікрофони", "Microphones", "Микрофоны"),
                t("Немає жодного мікрофона", "There are no microphones", "Нет ни одного микрофона"),
            ),
        };
        let (working, changed) = (m.working(), m.devices_changed());
        let nothing = rows.is_empty().then(|| small(none, p.muted));
        let rows: Vec<_> = rows
            .into_iter()
            .enumerate()
            .map(|(i, d)| {
                let color = match d.tone {
                    Tone::Good => p.after,
                    Tone::Warn => p.warn,
                    Tone::Normal | Tone::Quiet => p.muted,
                };
                let (id, on) = (d.id.clone(), d.on);
                list_row(("device-row", i), bold(d.name.clone()), small(d.below, color), &p)
                    .aria_label(d.name.clone())
                    .child(switch(("device-switch", i), on, !working, d.name, &p))
                    .tooltip(tip(t(
                        "Увімкни, щоб SimpleEQ обробляв звук цього пристрою, і натисни «Застосувати» внизу",
                        "Switch it on for SimpleEQ to work on the sound of this device, then press Apply below",
                        "Включи, чтобы SimpleEQ обрабатывал звук этого устройства, и нажми «Применить» внизу",
                    )))
                    .on_click(act(&self.core, move |m| m.pick_device(&id, !on)))
            })
            .collect();
        let apply = t("Застосувати", "Apply", "Применить");
        let can = changed && !working && !m.demo;
        let foot = self
            .foot(s, &p)
            .child(small(
                t(
                    "Windows попросить дозвіл адміністратора, звук зникне на кілька секунд. Вимкнеш пристрій тут, і все стане як було.",
                    "Windows will ask for permission and sound will stop for a few seconds. Switch a device off here to undo it.",
                    "Windows попросит разрешение администратора, звук пропадёт на несколько секунд. Выключишь устройство здесь, и всё станет как было.",
                ),
                p.muted,
            ))
            .child(if working {
                row().h(px(32.)).justify_center().child(Spinner::new()).into_any_element()
            } else {
                primary("apply", apply, can, &p)
                    .when(can, |d| d.on_click(act(&self.core, |m| m.apply_devices())))
                    .into_any_element()
            });
        page.child(small(title, p.faint).pb(px(6.))).children(nothing).child(scroll_list("devices", rows)).child(foot)
    }

    fn toast(&self, p: &Palette, cx: &App) -> Option<impl IntoElement + use<>> {
        let toast = self.core.read(cx).toast.as_ref()?;
        let bad = toast.bad.then(|| Icon::Warning.show(p.on_ink));
        Some(
            row().absolute().left_0().right(px(0.)).bottom(px(44.)).justify_center().child(
                row()
                    .id("toast")
                    .occlude()
                    .max_w(px(560.))
                    .min_h(px(40.))
                    .px(px(16.))
                    .py(px(8.))
                    .gap(px(8.))
                    .rounded(px(8.))
                    .bg(p.ink)
                    .text_color(p.on_ink)
                    .on_click(act(&self.core, |m| m.toast = None))
                    .children(bad)
                    .child(div().min_w_0().child(toast.text.clone())),
            ),
        )
    }
}

/// "+3,5" where there is no room for the unit.
fn num_only(v: f32) -> String {
    let text = db(v);
    text.split(' ').next().unwrap_or_default().to_owned()
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn list_row(id: impl Into<ElementId>, name: Div, below: Div, p: &Palette) -> Stateful<Div> {
    let raised = p.raised;
    row()
        .id(id.into())
        .role(Role::Button)
        .group("row")
        .tab_index(0)
        .min_h(px(52.))
        .flex_none()
        .gap(px(12.))
        .mx(px(-8.))
        .px(px(8.))
        .rounded(px(6.))
        .hover(move |s| s.bg(raised))
        .child(two_lines(name, below))
}

fn scroll_list(id: &'static str, rows: Vec<Stateful<Div>>) -> impl IntoElement {
    // The list is wider than its column, so that the marked row has room at both sides.
    div()
        .flex_1()
        .min_h_0()
        .mt(px(8.))
        .mx(px(-12.))
        .child(column().id(id).size_full().px(px(12.)).children(rows).overflow_y_scrollbar())
}

fn profile_menu(menu: PopupMenu, core: &Core, desk: &WeakEntity<Desk>, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let m = core.read(cx);
    let kind = m.kind;
    let active = m.settings[kind].active;
    let names: Vec<String> = m.settings[kind].profiles.iter().map(|p| presets::shown(&p.name)).collect();
    let many = names.len() > 1;
    let menu = menu.min_w(px(252.)).max_w(px(252.)).max_h(px(620.)).scrollable(names.len() > 7);
    let menu = names.into_iter().enumerate().fold(menu, |menu, (i, name)| {
        menu.item(entry(name, None, i == active).on_click(act(core, move |m| m.select_profile(i))))
    });
    let in_desk = |f: fn(&mut Desk, &mut Window, &mut Context<Desk>)| {
        let desk = desk.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            // Later, when the menu has given the focus back.
            let desk = desk.clone();
            window.defer(cx, move |window, cx| _ = desk.update(cx, |d, cx| f(d, window, cx)));
        }
    };
    let new = action(
        t("Новий профіль", "New profile", "Новый профиль"),
        t(
            "Порожній профіль без точок і плагінів, щоб налаштувати з нуля",
            "An empty profile without points or plugins, to set up from scratch",
            "Пустой профиль без точек и плагинов, чтобы настроить с нуля",
        ),
    );
    let menu = menu.separator().item(new.on_click(act(core, |m| m.new_profile())));
    let copy = action(
        t("Зробити копію", "Duplicate", "Сделать копию"),
        t(
            "Копія цього профілю, яку можна міняти, не чіпаючи оригінал",
            "A copy of this profile to change without touching the original",
            "Копия этого профиля, которую можно менять, не трогая оригинал",
        ),
    );
    let rename = action(
        t("Перейменувати", "Rename", "Переименовать"),
        t("Дати цьому профілю іншу назву", "Give this profile another name", "Дать этому профилю другое название"),
    );
    let import = action(
        t("Імпортувати профіль…", "Import a profile…", "Импортировать профиль…"),
        t(
            "Відкрити профіль із файлу: свій експортований або список фільтрів з AutoEq чи REW",
            "Open a profile from a file: one you exported, or a list of filters from AutoEq or REW",
            "Открыть профиль из файла: свой экспортированный или список фильтров из AutoEq или REW",
        ),
    );
    let export = action(
        t("Експортувати профіль…", "Export this profile…", "Экспортировать профиль…"),
        t(
            "Зберегти цей профіль у файл разом із точками, гучністю і плагінами, щоб перенести на інший комп'ютер",
            "Save this profile to a file with its points, level and plugins, to take it to another computer",
            "Сохранить этот профиль в файл вместе с точками, громкостью и плагинами, чтобы перенести на другой компьютер",
        ),
    );
    let delete = action(
        t("Видалити профіль", "Delete profile", "Удалить профиль"),
        t(
            "Прибрати цей профіль зі списку. Інші профілі лишаються",
            "Take this profile off the list. The other profiles stay",
            "Убрать этот профиль из списка. Другие профили остаются",
        ),
    );
    let menu = menu
        .separator()
        .item(copy.on_click(act(core, |m| m.duplicate_profile())))
        .item(rename.on_click(in_desk(Desk::start_rename)))
        .item(import.on_click(import_file(core)))
        .item(export.on_click(export_file(core)));
    if many { menu.separator().item(delete.on_click(act(core, |m| m.delete_profile()))) } else { menu }
}

/// The tests click everywhere, and a real dialog of Windows would open in front of whoever works at
/// the computer.
fn no_dialogs() -> bool {
    if cfg!(test) {
        eprintln!("a dialog was asked for");
    }
    cfg!(test)
}

fn import_file(core: &Core) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let core = core.clone();
    move |_, _, cx| {
        if no_dialogs() {
            return;
        }
        let core = core.clone();
        cx.spawn(async move |cx| {
            let dialog = rfd::AsyncFileDialog::new()
                .set_title(t("Імпорт профілю", "Import a profile", "Импорт профиля"))
                .add_filter(t("Профіль SimpleEQ", "SimpleEQ profile", "Профиль SimpleEQ"), &["txt"]);
            if let Some(file) = dialog.pick_file().await {
                core.update(cx, |m, cx| {
                    m.import(file.path());
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

fn export_file(core: &Core) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let core = core.clone();
    move |_, _, cx| {
        if no_dialogs() {
            return;
        }
        let core = core.clone();
        let name = core.read(cx).export_name();
        cx.spawn(async move |cx| {
            let dialog = rfd::AsyncFileDialog::new()
                .set_title(t("Експорт профілю", "Export the profile", "Экспорт профиля"))
                .add_filter(t("Профіль SimpleEQ", "SimpleEQ profile", "Профиль SimpleEQ"), &["txt"])
                .set_file_name(name);
            if let Some(file) = dialog.save_file().await {
                core.update(cx, |m, cx| {
                    m.export(file.path());
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl Render for Desk {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let s = Sizes::of(window);
        // Without a focus somewhere no key would arrive.
        if window.focused(cx).is_none() && !window.has_active_dialog(cx) {
            self.focus.focus(window, cx);
        }
        let step = |step: Step, fine: bool| move |desk: &mut Self, cx: &mut Context<Self>| desk.step(step, fine, cx);
        macro_rules! key {
            ($d:expr, $action:ty, $f:expr) => {
                $d.on_action(cx.listener(move |desk, _: &$action, _, cx| $f(desk, cx)))
            };
        }
        let root = column()
            .id("simpleeq")
            .key_context("SimpleEQ")
            .track_focus(&self.focus)
            .on_action(cx.listener(|desk, _: &Undo, _, cx| desk.change(cx, |m| m.step_history(true))))
            .on_action(cx.listener(|desk, _: &Redo, _, cx| desk.change(cx, |m| m.step_history(false))))
            .on_action(cx.listener(|desk, _: &Remove, _, cx| desk.change(cx, |m| m.remove_point())))
            .on_action(cx.listener(|desk, _: &Back, window, cx| desk.back(window, cx)));
        let root = key!(root, Left, step(Step::Left, false));
        let root = key!(root, Right, step(Step::Right, false));
        let root = key!(root, Up, step(Step::Up, false));
        let root = key!(root, Down, step(Step::Down, false));
        let root = key!(root, FineLeft, step(Step::Left, true));
        let root = key!(root, FineRight, step(Step::Right, true));
        let root = key!(root, FineUp, step(Step::Up, true));
        let root = key!(root, FineDown, step(Step::Down, true));

        let settings_open = self.core.read(cx).settings_open;
        let body = if settings_open {
            self.settings_page(&s, cx).into_any_element()
        } else {
            let stage = column()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(p.stage)
                .child(self.tools(&s, cx))
                .children(self.banner(&p, cx))
                .child(div().relative().flex_1().min_h_0().child(self.plot.clone()).children(self.toast(&p, cx)))
                .child(self.deck(&s, cx));
            row().size_full().items_start().child(stage).child(self.side(&s, cx)).into_any_element()
        };
        root.relative()
            .size_full()
            .bg(p.frame)
            .text_color(p.ink)
            .text_size(px(letters().body))
            .line_height(px(letters().body + 5.))
            .child(self.top(window, &s, cx))
            .child(
                div().relative().flex_1().min_h_0().child(body).when(settings_open, |d| d.children(self.toast(&p, cx))),
            )
            .children(self.news(&s, cx))
    }
}
