//! The settings page and the popup about new versions.

use super::design::text as letters;
use super::desk::{Desk, Sizes};
use super::parts::*;
use super::theme::{self, THEMES, bytes, pal, palette};
use crate::i18n::{self, t};
use crate::setup;
use crate::state::trouble_text;
use crate::update::{Install, State as News};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;

/// A small picture of the window in one of the looks.
fn preview(code: &str) -> Arc<Image> {
    let p = palette(code);
    let c = |c: Hsla| {
        let [r, g, b] = bytes(c);
        format!("#{r:02X}{g:02X}{b:02X}")
    };
    let (stage, frame, raised, ink) = (c(p.stage), c(p.frame), c(p.raised), c(p.ink));
    let (after, accent) = (c(p.after), c(p.accent));
    let marks = [18, 44, 70, 96].map(|x| format!(r#"<circle cx="{x}" cy="106" r="5.5" fill="{ink}"/>"#)).concat();
    let switches: String = [58, 72, 86]
        .map(|y| {
            format!(
                r#"<rect x="162" y="{y}" width="22" height="4" rx="2" fill="{raised}"/><rect x="190" y="{}" width="13" height="7" rx="3.5" fill="{accent}"/>"#,
                y - 2
            )
        })
        .concat();
    let sound = format!(
        r#"<path d="M0 96V74c14-2 22-24 34-24s14 20 26 22 18-12 28-10 16 16 30 18 24-2 36-2v18Z" fill="{after}" opacity=".5"/>"#
    );
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="420" height="248" viewBox="0 0 210 124"><rect width="210" height="124" rx="8" fill="{frame}"/><rect x="6" y="4" width="34" height="10" rx="3" fill="{stage}"/><rect y="12" width="154" height="84" fill="{stage}"/>{sound}<path d="M0 44c30 0 36 18 58 18s30-26 54-26 26 12 42 12" fill="none" stroke="{ink}" stroke-width="2.5"/><circle cx="112" cy="36" r="6" fill="{accent}"/>{marks}<circle cx="173" cy="32" r="12" fill="{raised}" stroke="{accent}" stroke-width="2"/><rect x="192" y="20" width="5" height="25" rx="1.5" fill="{accent}"/>{switches}</svg>"#
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
}

impl Desk {
    pub fn settings_page(&self, s: &Sizes, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = pal(cx);
        let (side, between) = if s.small { (28., 48.) } else { (32., 64.) };
        let least = if s.small { 56. } else { 60. };
        let title = |text: &'static str| {
            bold(text).text_size(px(letters().title)).line_height(px(letters().title + 6.)).mb(px(6.))
        };
        // One setting: what it is on the left, its control on the right.
        let option = move |name: &'static str, hint: Option<SharedString>, first: bool, control: AnyElement| {
            row()
                .min_h(px(least))
                .py(px(8.))
                .gap(px(24.))
                .when(!first, |d| d.border_t_1().border_color(p.line))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().child(name))
                        .children(hint.map(|h| small(h, p.muted))),
                )
                .child(div().flex_none().child(control))
        };
        let left = column()
            .flex_1()
            .min_w_0()
            .child(title(t("Вигляд", "Look", "Вид")))
            .child(self.themes(cx))
            .child(title(t("Загальне", "General", "Общее")).mt(px(12.)))
            .children(self.general(option, cx));
        let right = column()
            .flex_1()
            .min_w_0()
            .child(title(t("Плагіни", "Plugins", "Плагины")))
            .children(self.plugin_options(option, cx))
            .children(self.about(option, cx));
        let page = row()
            .items_start()
            .w_full()
            .max_w(px(1096.))
            .mx_auto()
            .px(px(side))
            .pt(px(if s.small { 20. } else { 26. }))
            .pb(px(24.))
            .gap(px(between))
            .child(left)
            .child(right);
        div().size_full().bg(p.stage).child(div().id("settings").size_full().child(page).overflow_y_scrollbar())
    }

    fn themes(&self, cx: &App) -> impl IntoElement + use<> {
        let p = pal(cx);
        let now = theme::known(&self.core.read(cx).settings.theme);
        row().items_start().gap(px(8.)).pt(px(8.)).pb(px(16.)).mx(px(-4.)).children(THEMES.map(|code| {
            let on = code == now;
            let name = theme::theme_name(code);
            column()
                .id(code)
                .role(Role::RadioButton)
                .aria_label(name)
                .tab_index(0)
                .w(px(132.))
                .flex_none()
                .gap(px(6.))
                .child(
                    div()
                        .p(px(2.))
                        .rounded(px(11.))
                        .border_2()
                        .border_color(if on { p.accent } else { transparent_black() })
                        .child(
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(p.edge)
                                .child(img(preview(code)).w_full().h(px(72.)).rounded(px(7.))),
                        ),
                )
                .child((if on { bold(name) } else { div().text_color(p.muted).child(name) }).text_center().truncate())
                .tooltip(tip(t(
                    "Змінює тільки вигляд програми. Звук лишається той самий",
                    "Changes only how the program looks. The sound stays the same",
                    "Меняет только вид программы. Звук остаётся тем же",
                )))
                .on_click(act(&self.core, move |m| m.settings.theme = code.into()))
                .test_support()
        }))
    }

    fn general(
        &self,
        option: impl Fn(&'static str, Option<SharedString>, bool, AnyElement) -> Div,
        cx: &App,
    ) -> Vec<Div> {
        let p = pal(cx);
        let m = self.core.read(cx);
        let languages = i18n::Language::ALL;
        let codes: Vec<&'static str> = languages.iter().map(|l| l.1).collect();
        let core = self.core.clone();
        let language = Choice {
            id: "language",
            names: languages.iter().map(|l| l.2).collect(),
            chosen: languages.iter().position(|l| l.0 == i18n::language()).unwrap_or(0),
            on_stage: true,
            stretch: false,
        };
        let language = language.show(&p, move |i, _, cx| {
            let code = codes[i];
            core.update(cx, |m, cx| {
                m.settings.language = code.into();
                cx.notify();
            })
        });
        let (auto, check) = (m.autostart(), m.settings.check_updates);
        let start = t("Запускати разом з Windows", "Start with Windows", "Запускать вместе с Windows");
        let updates = t("Перевіряти оновлення", "Check for updates", "Проверять обновления");
        let quit = t("Вийти", "Quit", "Выйти");
        vec![
            option(t("Мова", "Language", "Язык"), None, true, language.into_any_element()),
            option(
                start,
                Some(
                    t(
                        "SimpleEQ відкриється одразу в треї й почне обробляти звук",
                        "SimpleEQ starts in the tray and processes your sound right away",
                        "SimpleEQ откроется сразу в трее и начнёт обрабатывать звук",
                    )
                    .into(),
                ),
                false,
                switch("autostart", auto, true, start, &p)
                    .on_click(act(&self.core, move |m| m.set_autostart(!auto)))
                    .into_any_element(),
            ),
            option(
                updates,
                Some(
                    t(
                        "Раз на день питає GitHub, чи є нова версія",
                        "Asks GitHub once a day whether there is a new version",
                        "Раз в день спрашивает GitHub, есть ли новая версия",
                    )
                    .into(),
                ),
                false,
                switch("check-updates", check, true, updates, &p)
                    .on_click(act(&self.core, move |m| m.settings.check_updates = !check))
                    .test_support()
                    .into_any_element(),
            ),
            option(
                quit,
                Some(
                    t(
                        "Хрестик лише ховає в трей, а тут обробка вимикається",
                        "The window's X only hides it. This stops the processing",
                        "Крестик только прячет в трей, а тут обработка выключается",
                    )
                    .into(),
                ),
                false,
                button("quit", quit, true, &p).on_click(act(&self.core, |m| m.quitting = true)).into_any_element(),
            ),
        ]
    }

    fn plugin_options(
        &self,
        option: impl Fn(&'static str, Option<SharedString>, bool, AnyElement) -> Div,
        cx: &App,
    ) -> Vec<AnyElement> {
        let p = pal(cx);
        let m = self.core.read(cx);
        let folders = m.settings.plugin_folders.clone();
        let buffer = m.settings.plugin_buffer;
        let hint = if folders.is_empty() {
            t("Ще не вибрано", "None chosen yet", "Ещё не выбраны")
        } else {
            t(
                "SimpleEQ шукає плагіни тільки тут",
                "SimpleEQ looks for plugins only here",
                "SimpleEQ ищет плагины только здесь",
            )
        };
        let add = button("add-folder", t("Додати…", "Add…", "Добавить…"), true, &p).on_click(self.choose_folder());
        let title = t("Папки з плагінами", "Plugin folders", "Папки с плагинами");
        let mut all = vec![option(title, Some(hint.into()), true, add.into_any_element()).into_any_element()];
        all.extend(folders.into_iter().enumerate().map(|(i, dir)| {
            let name = t("Більше не шукати тут", "Do not look here any more", "Больше не искать здесь");
            row()
                .id(("folder", i))
                .h(px(28.))
                .gap(px(4.))
                .tooltip(tip(dir.clone()))
                .child(small(dir, p.muted).min_w_0().truncate())
                .child(
                    icon_button(("remove-folder", i), Icon::Close, name, Look::Quiet, &p)
                        .size(px(24.))
                        .on_click(act(&self.core, move |m| m.remove_folder(i))),
                )
                .into_any_element()
        }));
        let title = t("Запас для важких плагінів", "Extra time for heavy plugins", "Запас для тяжёлых плагинов");
        let hint = t(
            "Допомагає, якщо звук із плагінами переривається. Додає 10 мс затримки",
            "Helps when sound with plugins breaks up. Adds 10 ms of delay",
            "Помогает, если звук с плагинами прерывается. Добавляет 10 мс задержки",
        );
        let control = switch("plugin-buffer", buffer, true, title, &p)
            .on_click(act(&self.core, move |m| m.settings.plugin_buffer = !buffer));
        all.push(option(title, Some(hint.into()), false, control.into_any_element()).into_any_element());
        all
    }

    fn about(
        &self,
        option: impl Fn(&'static str, Option<SharedString>, bool, AnyElement) -> Div,
        cx: &App,
    ) -> Vec<Div> {
        let p = pal(cx);
        let m = self.core.read(cx);
        let state = m.updates.state();
        let hint = match state {
            News::Unknown => t("Ще не перевірялося", "Not checked yet", "Ещё не проверялось"),
            News::Asking => t("Питаю GitHub…", "Asking GitHub…", "Спрашиваю GitHub…"),
            News::Latest => t("У тебе найновіша версія", "You have the latest version", "У тебя самая новая версия"),
            News::Newer => t("Є нова версія", "There is a new version", "Есть новая версия"),
            News::Failed => t(
                "Не вдалося перевірити. Подивись, чи є інтернет",
                "The check did not work. Is there an internet connection?",
                "Не удалось проверить. Посмотри, есть ли интернет",
            ),
        };
        let can_ask = state != News::Asking && !m.demo;
        let can_leave = m.can_leave_windows();
        let head = row()
            .mt(px(24.))
            .mb(px(4.))
            .justify_between()
            .child(
                bold(concat!("SimpleEQ ", env!("CARGO_PKG_VERSION")))
                    .text_size(px(letters().title))
                    .line_height(px(letters().title + 6.)),
            )
            .child(
                button("news", t("Що нового", "What is new", "Что нового"), true, &p)
                    .tooltip(tip(t(
                        "Показати, що змінилось у цій версії та в попередніх",
                        "Show what changed in this version and in the ones before",
                        "Показать, что изменилось в этой версии и в предыдущих",
                    )))
                    .on_click(act(&self.core, |m| m.open_news())),
            );
        let ask = button("ask", t("Перевірити", "Check now", "Проверить"), can_ask, &p)
            .when(can_ask, |d| d.on_click(act(&self.core, |m| m.updates.ask())));
        let open =
            button("github", t("Відкрити", "Open", "Открыть"), true, &p).on_click(|_, _, _| setup::open_home_page());
        let leave = button("leave", t("Прибрати…", "Remove…", "Убрать…"), can_leave, &p)
            .when(can_leave, |d| d.on_click(act(&self.core, |m| m.leave_windows())));
        let leave = row().gap(px(8.)).when(m.working(), |d| d.child(Spinner::new())).child(leave);
        vec![
            head,
            option(t("Оновлення", "Updates", "Обновления"), Some(hint.into()), true, ask.into_any_element()),
            option(
                t("Сторінка на GitHub", "Page on GitHub", "Страница на GitHub"),
                Some(
                    t(
                        "Інструкція, помилки, код. Навушники з бази AutoEq",
                        "Instructions, problems, code. Headphones from AutoEq",
                        "Инструкция, ошибки, код. Наушники из базы AutoEq",
                    )
                    .into(),
                ),
                false,
                open.into_any_element(),
            ),
            option(
                t("Прибрати SimpleEQ з Windows", "Remove SimpleEQ from Windows", "Убрать SimpleEQ из Windows"),
                Some(
                    t(
                        "Прибирає все, що SimpleEQ додав до Windows, і повертає звук як був. Твої профілі лишаються",
                        "Takes out everything SimpleEQ added to Windows and restores your sound. Your profiles stay",
                        "Убирает всё, что SimpleEQ добавил в Windows, и возвращает звук как был. Твои профили останутся",
                    )
                    .into(),
                ),
                false,
                leave.into_any_element(),
            ),
        ]
    }

    /// What is new, in the lower right corner: in versions that are out, or else in this one.
    pub fn news(&self, s: &Sizes, cx: &App) -> Option<impl IntoElement + use<>> {
        let p = pal(cx);
        let m = self.core.read(cx);
        if !m.news_open {
            return None;
        }
        let (title, releases) = m.news();
        let several = releases.len() > 1;
        let lines = releases.iter().flat_map(|r| {
            let head = several.then(|| bold(r.name()).text_color(p.muted).mt(px(4.)));
            let each = r.changes().iter().map(|line| {
                row()
                    .items_start()
                    .gap(px(10.))
                    .child(div().mt(px(7.)).size(px(4.)).flex_none().rounded(px(2.)).bg(p.muted))
                    .child(div().flex_1().min_w_0().child(line.clone()))
            });
            head.into_iter().chain(each).collect::<Vec<_>>()
        });
        let list = column().gap(px(8.)).children(lines);
        let close = icon_button("close-news", Icon::Close, t("Закрити", "Close", "Закрыть"), Look::Quiet, &p)
            .on_click(act(&self.core, |m| m.news_open = false));
        let shadow = BoxShadow {
            color: if p.light { p.ink.opacity(0.18) } else { black().opacity(0.6) },
            offset: point(px(0.), px(12.)),
            blur_radius: px(32.),
            spread_radius: px(0.),
            inset: false,
        };
        Some(
            column()
                .id("news-popup")
                .occlude()
                .absolute()
                .right(px(16.))
                .bottom(px(16.))
                .w(px(400.))
                .max_h(px(s.height - 80.))
                .px(px(20.))
                .pt(px(14.))
                .pb(px(20.))
                .rounded(px(10.))
                .bg(p.frame)
                .border_1()
                .border_color(p.edge)
                .shadow(vec![shadow])
                .child(
                    row()
                        .flex_none()
                        .justify_between()
                        .mr(px(-8.))
                        .mb(px(8.))
                        .child(bold(title).text_size(px(letters().title)).line_height(px(letters().title + 6.)))
                        .child(close),
                )
                .child(div().id("news-list").flex_1().min_h_0().child(list).overflow_y_scroll())
                .children(m.place_after_update().map(|text| small(text, p.muted).flex_none().mt(px(14.))))
                .when(!m.updates.newer().is_empty(), |d| d.child(self.install(cx))),
        )
    }

    /// The button that brings the new version, and how far it is.
    fn install(&self, cx: &App) -> impl IntoElement + use<> {
        let p = pal(cx);
        let m = self.core.read(cx);
        let part = column().flex_none().mt(px(16.)).gap(px(12.));
        let failed = match &m.updates.install {
            Install::Loading(progress) => {
                let done = progress.part();
                let text = t("Завантажую…", "Downloading…", "Скачиваю…");
                return part
                    .child(
                        div()
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(p.press)
                            .child(div().h_full().w(relative(done)).rounded(px(2.)).bg(p.ink)),
                    )
                    .child(
                        row()
                            .justify_between()
                            .child(small(text, p.muted))
                            .child(small(format!("{}%", (done * 100.) as u32), p.muted)),
                    );
            }
            Install::Ready => {
                return part.child(small(t("Перезапускаюся…", "Restarting…", "Перезапускаюсь…"), p.muted));
            }
            Install::Idle => None,
            Install::Failed(trouble) => Some(trouble_text(trouble)),
        };
        let name = if failed.is_some() {
            t("Спробувати ще раз", "Try again", "Попробовать ещё раз")
        } else {
            t("Оновити", "Update", "Обновить")
        };
        let text = match failed {
            Some(text) => small(text, p.bad),
            None => small(
                t(
                    "SimpleEQ завантажить нову версію і перезапуститься. Профілі лишаться, а звук кілька секунд буде без обробки.",
                    "SimpleEQ downloads the new version and restarts. Your profiles stay, and for a few seconds your sound is not processed.",
                    "SimpleEQ скачает новую версию и перезапустится. Профили останутся, а звук несколько секунд будет без обработки.",
                ),
                p.muted,
            ),
        };
        let github = failed.map(|_| {
            button("download-page", t("Відкрити GitHub", "Open GitHub", "Открыть GitHub"), true, &p)
                .on_click(|_, _, _| setup::open_download_page())
        });
        part.child(text).child(
            row()
                .gap(px(8.))
                .child(primary("install", name, true, &p).on_click(act(&self.core, |m| m.install_update())))
                .children(github),
        )
    }
}
