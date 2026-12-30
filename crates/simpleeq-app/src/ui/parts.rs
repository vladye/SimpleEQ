//! Buttons, switches, dials and the other controls of the window.

use super::Core;
use super::design::text as letters;
use super::theme::{FONT, Palette, lighter, pal, shade};
use crate::state::SimpleEq;
use gpui_kit::base::Selectable;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use simpleeq_core::biquad::FilterKind;
use std::borrow::Cow;
use std::f32::consts::PI;
use std::ops::RangeInclusive;
use std::rc::Rc;

// ------------------------------------------------------------------ icons

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icon {
    Microphone,
    Speaker,
    Tune,
    Headphones,
    Power,
    Undo,
    Redo,
    Down,
    Right,
    Back,
    Plus,
    Trash,
    More,
    Window,
    Search,
    Folder,
    Check,
    Close,
    Warning,
    Filter(FilterKind),
    WindowMinimize,
    WindowMaximize,
    WindowClose,
}

impl Icon {
    /// All in a box of 16, except the three of the window with a box of 10.
    fn path(self) -> &'static str {
        use FilterKind::*;
        match self {
            Icon::Microphone => {
                "M8 1.75A2.25 2.25 0 0 1 10.25 4v3.5a2.25 2.25 0 0 1-4.5 0V4A2.25 2.25 0 0 1 8 1.75ZM3.5 7.5a4.5 4.5 0 0 0 9 0M8 12v2.25"
            }
            Icon::Speaker => "M2.25 6v4h2.5L8.5 13V3L4.75 6ZM11 5.75a3.25 3.25 0 0 1 0 4.5M12.9 3.9a6 6 0 0 1 0 8.2",
            Icon::Tune => {
                "M2.25 5h5.5M11.25 5h2.5M2.25 11h2.5M8.25 11h5.5M11.25 5a1.75 1.75 0 1 1-3.5 0 1.75 1.75 0 0 1 3.5 0ZM8.25 11a1.75 1.75 0 1 1-3.5 0 1.75 1.75 0 0 1 3.5 0Z"
            }
            Icon::Headphones => {
                "M2.25 11V8.25a5.75 5.75 0 0 1 11.5 0V11M2.25 9.75h1.5a1 1 0 0 1 1 1v2a1 1 0 0 1-1 1h-.5a1 1 0 0 1-1-1ZM13.75 9.75h-1.5a1 1 0 0 0-1 1v2a1 1 0 0 0 1 1h.5a1 1 0 0 0 1-1Z"
            }
            Icon::Power => "M8 1.75v5.5M4.6 4a5.5 5.5 0 1 0 6.8 0",
            Icon::Undo => "M5.75 3 2.5 6.25 5.75 9.5M2.5 6.25h7a3.75 3.75 0 0 1 0 7.5h-3",
            Icon::Redo => "M10.25 3l3.25 3.25-3.25 3.25M13.5 6.25h-7a3.75 3.75 0 0 0 0 7.5h3",
            Icon::Down => "M4 6.25l4 4 4-4",
            Icon::Right => "M6.25 4l4 4-4 4",
            Icon::Back => "M7 3.5 2.5 8 7 12.5M2.5 8h11",
            Icon::Plus => "M8 3v10M3 8h10",
            Icon::Trash => "M2.75 4.25h10.5M6 4.25V2.5h4v1.75M4 4.25l.6 9.25h6.8l.6-9.25M6.75 7v4M9.25 7v4",
            Icon::More => "M3.4 8h.2M7.9 8h.2M12.4 8h.2",
            Icon::Window => "M2.25 3.25h11.5v9.5H2.25ZM2.25 6.25h11.5",
            Icon::Search => "M7 2.5a4.5 4.5 0 1 0 0 9 4.5 4.5 0 0 0 0-9ZM10.25 10.25l3.25 3.25",
            Icon::Folder => "M2.25 3.75v8.75h11.5V5.5h-6L6.25 3.75Z",
            Icon::Check => "M3.25 8.5l3.25 3.25 6.25-7.5",
            Icon::Close => "M4 4l8 8M12 4l-8 8",
            Icon::Warning => "M8 2.5l6.25 10.75H1.75ZM8 6.5v3M8 11.4v.1",
            Icon::Filter(Peak) => "M1.5 11.5c3.8 0 4-8 6.5-8s2.7 8 6.5 8",
            Icon::Filter(LowShelf) => "M1.5 4.5h3c3 0 3 7 6 7h4",
            Icon::Filter(HighShelf) => "M1.5 11.5h4c3 0 3-7 6-7h3",
            Icon::Filter(HighPass) => "M2 13C3.5 7 5 4.5 8.5 4.5h6",
            Icon::Filter(LowPass) => "M14 13C12.5 7 11 4.5 7.5 4.5h-6",
            Icon::Filter(BandPass) => "M2.5 13C4 6.5 5.5 3.5 8 3.5s4 3 5.5 9.5",
            Icon::Filter(Notch) => "M1.5 4.5h3.5c2 0 2.2 8 3 8s1-8 3-8h3.5",
            Icon::Filter(AllPass) => "M1.5 8h3.75M10.75 8h3.75M10.75 8a2.75 2.75 0 1 1-5.5 0 2.75 2.75 0 0 1 5.5 0Z",
            Icon::WindowMinimize => "M0 5h10",
            Icon::WindowMaximize => "M.5.5h9v9h-9Z",
            Icon::WindowClose => "M0 0l10 10M10 0 0 10",
        }
    }

    fn all() -> impl Iterator<Item = Icon> {
        use Icon::*;
        [
            Microphone,
            Speaker,
            Tune,
            Headphones,
            Power,
            Undo,
            Redo,
            Down,
            Right,
            Back,
            Plus,
            Trash,
            More,
            Window,
            Search,
            Folder,
            Check,
            Close,
            Warning,
            WindowMinimize,
            WindowMaximize,
            WindowClose,
        ]
        .into_iter()
        .chain(FilterKind::ALL.map(Filter))
    }

    fn file(self) -> String {
        format!("simpleeq/{self:?}.svg")
    }

    fn picture(self) -> String {
        let (size, width) = match self {
            Icon::WindowMinimize | Icon::WindowMaximize | Icon::WindowClose => (10, 1.0),
            Icon::More => (16, 2.25), // its dots would hardly be seen otherwise
            _ => (16, 1.5),
        };
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}" fill="none" stroke="black" stroke-width="{width}" stroke-linecap="round" stroke-linejoin="round"><path d="{}"/></svg>"#,
            self.path()
        )
    }

    pub fn show(self, color: Hsla) -> Svg {
        svg().path(self.file()).size(px(16.)).flex_none().text_color(color)
    }
}

/// Our own icons, drawn from the paths above, and those of the kit.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.starts_with("simpleeq/") {
            return Ok(Icon::all().find(|i| i.file() == path).map(|i| i.picture().into_bytes().into()));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

// -------------------------------------------------------- calling SimpleEQ

/// A handler that does something with SimpleEQ and shows the result.
pub fn act<E: ?Sized>(
    core: &Core,
    f: impl Fn(&mut SimpleEq) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let core = core.clone();
    move |_, _, cx| {
        core.update(cx, |m, cx| {
            f(m);
            cx.notify();
        })
    }
}

/// What a dial, a slider or a number does with its new value.
pub type Change = Rc<dyn Fn(f32, &mut App)>;

/// The same for controls that hand over a new value.
pub fn set(core: &Core, f: impl Fn(&mut SimpleEq, f32) + 'static) -> Change {
    let core = core.clone();
    Rc::new(move |v, cx| {
        core.update(cx, |m, cx| {
            f(m, v);
            cx.notify();
        })
    })
}

// ----------------------------------------------------------- small pieces

pub fn row() -> Div {
    div().flex().flex_row().items_center()
}

pub fn column() -> Div {
    div().flex().flex_col()
}

pub fn small(text: impl Into<SharedString>, color: Hsla) -> Div {
    div().text_size(px(letters().small)).line_height(px(letters().small + 4.)).text_color(color).child(text.into())
}

pub fn bold(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

pub fn line(p: &Palette) -> Div {
    div().h(px(1.)).w_full().flex_none().bg(p.line)
}

/// Name above, something smaller below; both are cut when they are too long.
pub fn two_lines(name: Div, below: Div) -> Div {
    column().flex_1().min_w_0().child(name.truncate()).child(below.truncate())
}

pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// The surface of a button.
pub fn lifted<D: Styled>(d: D, p: &Palette) -> D {
    let shadow = |color: Hsla, down: f32, blur: f32, spread: f32| BoxShadow {
        color,
        offset: point(px(0.), px(down)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    };
    if p.light {
        d.bg(white()).border_1().border_color(p.edge).shadow(vec![shadow(p.ink.opacity(0.10), 1., 2., 0.)])
    } else {
        d.bg(p.raised)
    }
}

/// What every control that can be pressed has in common.
fn pressable(id: impl Into<ElementId>, name: impl Into<SharedString>, p: &Palette) -> Stateful<Div> {
    let ring = p.ink;
    div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(name.into())
        .flex_none()
        .tab_index(0)
        .focus_visible(move |s| s.border_2().border_color(ring))
}

pub fn button(id: impl Into<ElementId>, text: impl Into<SharedString>, enabled: bool, p: &Palette) -> Stateful<Div> {
    let text = text.into();
    let (hover, press) = (p.hover, p.press);
    let b = pressable(id, text.clone(), p).flex().items_center().gap(px(8.)).h(px(32.)).px(px(12.)).rounded(px(6.));
    let b = b.whitespace_nowrap();
    if enabled {
        let b = lifted(b, p).hover(move |s| s.bg(hover)).active(move |s| s.bg(press));
        if text.is_empty() { b } else { b.child(text) }
    } else {
        b.border_1().border_color(p.line).text_color(p.faint).child(text)
    }
}

/// The one button that matters most.
pub fn primary(id: impl Into<ElementId>, text: impl Into<SharedString>, enabled: bool, p: &Palette) -> Stateful<Div> {
    let text = text.into();
    let b =
        pressable(id, text.clone(), p).flex().items_center().justify_center().h(px(32.)).px(px(12.)).rounded(px(6.));
    let b = b.whitespace_nowrap().font_weight(FontWeight::SEMIBOLD);
    if enabled {
        let accent = p.accent;
        b.bg(accent)
            .text_color(p.on_accent)
            .hover(move |s| s.bg(accent.opacity(0.88)))
            .active(move |s| s.bg(accent.opacity(0.76)))
            .child(text)
    } else {
        b.bg(p.raised).text_color(p.faint).child(text)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Quiet,
    /// Something is running because of it.
    Lit,
    Disabled,
}

pub fn icon_button(
    id: impl Into<ElementId>,
    icon: Icon,
    name: impl Into<SharedString>,
    look: Look,
    p: &Palette,
) -> Stateful<Div> {
    let name = name.into();
    let b = pressable(id, name.clone(), p).group("icon").flex().items_center().justify_center();
    let b = b.size(px(32.)).rounded(px(6.));
    let (raised, hover, ink) = (p.raised, p.hover, p.ink);
    match look {
        Look::Disabled => b.child(icon.show(p.off)),
        Look::Lit => b.bg(p.accent).tooltip(tip(name)).child(icon.show(p.on_accent)),
        Look::Quiet => b
            .hover(move |s| s.bg(raised))
            .active(move |s| s.bg(hover))
            .tooltip(tip(name))
            .child(icon.show(p.muted).group_hover("icon", move |s| s.text_color(ink))),
    }
}

/// Shows a state; whoever uses it decides what a click does.
pub fn switch(
    id: impl Into<ElementId>,
    on: bool,
    enabled: bool,
    name: impl Into<SharedString>,
    p: &Palette,
) -> Stateful<Div> {
    let (back, knob) = match (on, enabled) {
        (true, true) => (p.accent, p.on_accent),
        (true, false) => (p.off, p.frame),
        (false, true) => (p.off, if p.light { white() } else { p.ink }),
        (false, false) => (p.press, p.faint),
    };
    pressable(id, name, p)
        .role(Role::Switch)
        .relative()
        .w(px(34.))
        .h(px(20.))
        .rounded(px(10.))
        .bg(back)
        .when(enabled && !on, |d| d.hover(move |s| s.bg(back.opacity(0.8))))
        .child(div().absolute().left(px(if on { 17. } else { 3. })).top(px(3.)).size(px(14.)).rounded(px(7.)).bg(knob))
}

/// A choice between a few things. `on_stage`: it lies on the colour of the graph.
pub struct Choice<'a> {
    pub id: &'static str,
    pub names: Vec<&'a str>,
    pub chosen: usize,
    pub on_stage: bool,
    pub stretch: bool,
}

impl Choice<'_> {
    pub fn show(self, p: &Palette, pick: impl Fn(usize, &mut Window, &mut App) + 'static) -> Div {
        self.show_with(p, &[], pick)
    }

    /// The same, and every thing to choose says what it does when the pointer rests on it.
    pub fn show_with(
        self,
        p: &Palette,
        hints: &[&'static str],
        pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Div {
        let pick = Rc::new(pick);
        let ink = p.ink;
        let bar = row().flex_none().h(px(32.)).p(px(2.)).rounded(px(6.));
        let bar =
            if self.on_stage { bar.bg(p.frame).border_1().border_color(p.line).p(px(1.)) } else { bar.bg(p.raised) };
        bar.when(self.stretch, |d| d.flex_1().min_w_0()).children(self.names.into_iter().enumerate().map(
            |(i, name)| {
                let on = i == self.chosen;
                let pick = pick.clone();
                pressable((self.id, i), name.to_owned(), p)
                    .role(Role::RadioButton)
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(28.))
                    .min_w(px(32.))
                    .px(px(if self.stretch { 4. } else { 10. }))
                    .rounded(px(4.))
                    .whitespace_nowrap()
                    .when(self.stretch, |d| d.flex_1())
                    .map(|d| {
                        if on {
                            (if p.light { lifted(d, p) } else { d.bg(p.pill) }).font_weight(FontWeight::SEMIBOLD)
                        } else {
                            d.text_color(p.muted).hover(move |s| s.text_color(ink))
                        }
                    })
                    .when_some(hints.get(i).copied(), |d, hint| d.tooltip(tip(hint)))
                    .on_click(move |_, window, cx| pick(i, window, cx))
                    .child(name.to_owned())
                    .test_support()
            },
        ))
    }
}

// ------------------------------------------------------- dragging something

/// Follows the pointer everywhere while the button is down, also outside the window.
fn follow(
    held: bool,
    moved: impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static,
    released: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let watch = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        if !held {
            return;
        }
        let released = Rc::new(released);
        let lost = released.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            if e.pressed_button == Some(MouseButton::Left) { moved(e, window, cx) } else { lost(window, cx) }
        });
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if phase.bubble() && e.button == MouseButton::Left {
                released(window, cx);
            }
        });
    };
    canvas(|_, _, _| (), watch).absolute().size_0()
}

fn arc(c: Point<Pixels>, r: f32, from: f32, to: f32, width: f32, color: Hsla, window: &mut Window) {
    let (from, to) = (from.min(to), from.max(to));
    if to - from < 0.02 {
        return;
    }
    // Zero is at the top.
    let on = |a: f32| point(c.x + px(r * a.sin()), c.y - px(r * a.cos()));
    let mut path = stroke(width);
    path.move_to(on(from));
    path.arc_to(point(px(r), px(r)), px(0.), to - from > PI, true, on(to));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

pub fn stroke(width: f32) -> PathBuilder {
    PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_join: LineJoin::Round,
        line_cap: LineCap::Round,
        ..Default::default()
    }))
}

actions!(dial, [More, Less, FineMore, FineLess]);

pub fn bind_dial_keys(cx: &mut App) {
    let on = Some("Dial");
    cx.bind_keys([
        KeyBinding::new("up", More, on),
        KeyBinding::new("right", More, on),
        KeyBinding::new("down", Less, on),
        KeyBinding::new("left", Less, on),
        KeyBinding::new("shift-up", FineMore, on),
        KeyBinding::new("shift-right", FineMore, on),
        KeyBinding::new("shift-down", FineLess, on),
        KeyBinding::new("shift-left", FineLess, on),
    ]);
}

/// A dial with zero at the top. Drag up, turn the wheel, use the arrows; a double click gives zero.
#[derive(IntoElement)]
pub struct Dial {
    pub id: ElementId,
    pub name: SharedString,
    pub value: f32,
    /// Greatest value that can be set, and the one at the end of the scale.
    pub limit: f32,
    pub shown: f32,
    pub size: f32,
    pub on: bool,
    /// The value begins at the left end instead of at the top.
    pub from_left: bool,
    /// What a double click gives, and one step of the wheel or the arrows.
    pub reset: f32,
    pub step: f32,
    pub change: Change,
}

impl RenderOnce for Dial {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Where the drag began: height of the pointer and value.
        let drag = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<(Pixels, f32)>);
        let p = pal(cx);
        let Self { id, name, value, limit, shown, size: big, on, from_left, reset, step, change } = self;
        let held = drag.read(cx).is_some();
        let width = if big > 100. {
            5.
        } else if big > 45. {
            3.5
        } else {
            3.
        };
        let hot = window.use_keyed_state((id.clone(), "hot"), cx, |_, _| false);
        let is_hot = held || *hot.read(cx);
        let face = canvas(
            |_, _, _| (),
            move |b, (), window, _| {
                let c = b.center();
                let r = big / 2. - width / 2. - 0.5;
                let end = PI * 0.75;
                let now = (value / shown).clamp(-1.0, 1.0) * end;
                let bright = if on { p.accent } else { p.faint };
                let track = p.press.opacity(if p.light { 1.0 } else { 0.7 });
                arc(c, r, -end, end, width, track, window);
                arc(c, r, if from_left { -end } else { 0.0 }, now, width, bright, window);

                let inner = r - width - big * 0.035;
                let round =
                    |r: f32, down: f32| Bounds::centered_at(point(c.x, c.y + px(down)), size(px(r * 2.), px(r * 2.)));
                let disc = |b: Bounds<Pixels>, r: f32, top: Hsla, bottom: Hsla, edge: Hsla| {
                    quad(b, px(r), shade(top, bottom), px(1.), edge, BorderStyle::Solid)
                };
                let glow = if is_hot { 0.05 } else { 0.0 };
                let light = |c: Hsla, by: f32| lighter(c, by + glow);
                if p.light {
                    window.paint_quad(fill(round(inner, 2.), black().opacity(0.10)).corner_radii(px(inner)));
                }
                let at = |a: f32, r: f32| point(c.x + px(r * a.sin()), c.y - px(r * a.cos()));
                let (top, bottom) =
                    if p.light { (white(), p.raised) } else { (light(p.raised, 0.06), light(p.raised, -0.02)) };
                window.paint_quad(disc(round(inner, 0.), inner, top, bottom, light(p.press, 0.02)));
                let mut hand = stroke(if big > 80. { 4. } else { 3. });
                hand.move_to(at(now, inner * 0.5));
                hand.line_to(at(now, inner - if big > 80. { 7. } else { 4.5 }));
                if let Ok(hand) = hand.build() {
                    window.paint_path(hand, if on { p.ink } else { bright });
                }
            },
        )
        .size(px(big));

        let by = |step: f32| {
            let change = change.clone();
            move |_: &mut Window, cx: &mut App| {
                let v = ((value + step) * 10.0).round() / 10.0;
                change(v.clamp(-limit, limit), cx)
            }
        };
        let (more, less, fine_more, fine_less) = (by(step), by(-step), by(step / 5.0), by(-step / 5.0));
        let (wheel_up, wheel_down) = (by(step), by(-step));
        let (begin, end, moving, zero) = (drag.clone(), drag.clone(), drag, change.clone());
        let ring = p.ink;
        div()
            .id(id)
            .role(Role::Slider)
            .aria_label(name)
            .key_context("Dial")
            .tab_index(0)
            .flex_none()
            .size(px(big))
            .rounded(px(big / 2.))
            .focus_visible(move |s| s.border_1().border_color(ring))
            .cursor(CursorStyle::ResizeUpDown)
            .on_action(move |_: &More, window, cx| more(window, cx))
            .on_action(move |_: &Less, window, cx| less(window, cx))
            .on_action(move |_: &FineMore, window, cx| fine_more(window, cx))
            .on_action(move |_: &FineLess, window, cx| fine_less(window, cx))
            .on_hover(move |over, _, cx| {
                hot.update(cx, |h, cx| {
                    *h = *over;
                    cx.notify();
                })
            })
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                if e.click_count == 2 {
                    zero(reset, cx);
                } else {
                    begin.update(cx, |d, cx| {
                        *d = Some((e.position.y, value));
                        cx.notify();
                    });
                }
            })
            .on_scroll(move |e, window, cx| {
                let y = e.delta.pixel_delta(px(20.)).y;
                if y > px(0.) {
                    wheel_up(window, cx);
                } else if y < px(0.) {
                    wheel_down(window, cx);
                }
                cx.stop_propagation();
            })
            .child(face)
            .child(follow(
                held,
                move |e, _, cx| {
                    let Some((y, from)) = *moving.read(cx) else { return };
                    let up = (y - e.position.y) / px(1.);
                    // Shift for small steps, and zero is easy to hit.
                    let v = from + up * shown / if e.modifiers.shift { 600. } else { 120. };
                    let v = if v.abs() < 0.15 { 0.0 } else { (v * 10.0).round() / 10.0 };
                    change(v.clamp(-limit, limit), cx);
                },
                move |_, cx| {
                    end.update(cx, |d, cx| {
                        *d = None;
                        cx.notify();
                    })
                },
            ))
            .test_support()
    }
}

/// A line with a knob. `value` runs from 0 to 1.
#[derive(IntoElement)]
pub struct Slide {
    pub id: ElementId,
    pub name: SharedString,
    pub value: f32,
    pub on: bool,
    /// What it lies on, for the gap around the knob.
    pub back: Hsla,
    pub change: Change,
}

impl RenderOnce for Slide {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let held = window.use_keyed_state(self.id.clone(), cx, |_, _| false);
        let p = pal(cx);
        let Self { id, name, value, on, back, change } = self;
        let holding = *held.read(cx);
        let by = |step: f32| {
            let change = change.clone();
            move |cx: &mut App| change((value + step).clamp(0.0, 1.0), cx)
        };
        let (more, less, fine_more, fine_less) = (by(0.05), by(-0.05), by(0.01), by(-0.01));
        let paint = move |b: Bounds<Pixels>, hit: Hitbox, window: &mut Window, _: &mut App| {
            let y = b.center().y;
            let (left, room) = (b.left() + px(7.), b.size.width - px(14.));
            let x = left + room * value.clamp(0.0, 1.0);
            let track =
                |from: Pixels, to: Pixels| Bounds::new(point(from, y - px(2.)), size((to - from).max(px(0.)), px(4.)));
            window.paint_quad(fill(track(b.left(), b.right()), p.press).corner_radii(px(2.)));
            let (part, knob) = if on { (p.accent, p.ink) } else { (p.off, p.off) };
            window.paint_quad(fill(track(b.left(), x), part).corner_radii(px(2.)));
            let r = if on && (holding || hit.is_hovered(window)) { 8. } else { 7. };
            let round = |r: f32| Bounds::centered_at(point(x, y), size(px(r * 2.), px(r * 2.)));
            window.paint_quad(fill(round(r + 3.), back).corner_radii(px(r + 3.)));
            window.paint_quad(fill(round(r), knob).corner_radii(px(r)));
            if !on {
                return;
            }
            let at = move |x: Pixels| ((x - left) / room).clamp(0.0, 1.0);
            let (begin, first) = (held.clone(), change.clone());
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && e.button == MouseButton::Left && hit.is_hovered(window) {
                    begin.update(cx, |h, cx| {
                        *h = true;
                        cx.notify();
                    });
                    first(at(e.position.x), cx);
                }
            });
            if holding {
                let end = held.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase.bubble() && e.pressed_button == Some(MouseButton::Left) {
                        change(at(e.position.x), cx);
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase.bubble() {
                        end.update(cx, |h, cx| {
                            *h = false;
                            cx.notify();
                        });
                    }
                });
            }
        };
        let ring = p.ink;
        div()
            .id(id)
            .role(Role::Slider)
            .aria_label(name)
            .key_context("Dial")
            .when(on, |d| d.tab_index(0))
            .flex_1()
            .min_w(px(60.))
            .h(px(20.))
            .rounded(px(6.))
            .focus_visible(move |s| s.border_1().border_color(ring))
            .on_action(move |_: &More, _, cx| more(cx))
            .on_action(move |_: &Less, _, cx| less(cx))
            .on_action(move |_: &FineMore, _, cx| fine_more(cx))
            .on_action(move |_: &FineLess, _, cx| fine_less(cx))
            .child(canvas(|b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal), paint).size_full())
    }
}

// ---------------------------------------------------------------- numbers

/// A number that can be dragged, or clicked and typed.
#[derive(IntoElement)]
pub struct Number {
    pub id: ElementId,
    pub name: SharedString,
    pub value: f32,
    pub text: String,
    pub range: RangeInclusive<f32>,
    /// Change for one pixel; as a share of the value when `share` is set.
    pub speed: f32,
    pub share: bool,
    pub parse: fn(&str) -> Option<f64>,
    pub change: Change,
    /// Size of the text and width of the field while typing.
    pub size: f32,
    pub width: f32,
    pub color: Hsla,
    pub strong: bool,
    pub boxed: bool,
}

#[derive(Default)]
struct Typing {
    field: Option<(Entity<InputState>, Subscription)>,
    /// Where the button went down, the value then, and whether it has been moved since.
    drag: Option<(Pixels, f32, bool)>,
}

impl RenderOnce for Number {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| Typing::default());
        let p = pal(cx);
        let Self { id, name, value, text, range, speed, share, parse, change, size: big, width, color, strong, boxed } =
            self;
        let base = div()
            .id(id)
            .role(Role::SpinButton)
            .aria_label(name)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .text_size(px(big))
            .line_height(px(big + if big < 12.5 { 4. } else { 6. }))
            .whitespace_nowrap()
            .when(strong, |d| d.font_weight(FontWeight::SEMIBOLD))
            .when(boxed, |d| d.h(px(32.)).min_w(px(58.)));

        if let Some((field, _)) = &state.read(cx).field {
            let back = state.clone();
            return base
                .w(px(width))
                .bg(p.stage)
                .border_1()
                .border_color(p.ink)
                .on_key_down(move |e, window, cx| {
                    if e.keystroke.key == "escape" {
                        window.blur(cx);
                        back.update(cx, |s, cx| {
                            s.field = None;
                            cx.notify();
                        });
                        cx.stop_propagation();
                    }
                })
                .child(Input::new(field).appearance(false).text_size(px(big)).px(px(4.)).h(px(big + 6.)))
                .test_support();
        }

        let holding = state.read(cx).drag.is_some();
        let raised = p.raised;
        let (begin, moving, end) = (state.clone(), state.clone(), state);
        let typed = change.clone();
        let (low, high) = (*range.start(), *range.end());
        let start_text = text.clone();
        base.text_color(color)
            .cursor(CursorStyle::ResizeUpDown)
            .map(|d| {
                if boxed {
                    d.px(px(8.)).border_1().border_color(p.edge).hover(move |s| s.bg(raised).border_color(raised))
                } else {
                    d.px(px(5.)).hover(move |s| s.bg(raised))
                }
            })
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                begin.update(cx, |s, cx| {
                    s.drag = Some((e.position.y, value, false));
                    cx.notify();
                });
            })
            .child(text)
            .child(follow(
                holding,
                move |e, _, cx| {
                    let Some((y, from, moved)) = moving.read(cx).drag else { return };
                    let up = (y - e.position.y) / px(1.);
                    if !moved && up.abs() < 3. {
                        return;
                    }
                    if !moved {
                        moving.update(cx, |s, _| s.drag = Some((y, from, true)));
                    }
                    let up = if e.modifiers.shift { up * 0.2 } else { up };
                    let v = if share { from * (up * speed).exp() } else { from + up * speed };
                    change(v.clamp(low, high), cx);
                },
                move |window, cx| {
                    let Some((_, _, moved)) = end.update(cx, |s, cx| {
                        cx.notify();
                        s.drag.take()
                    }) else {
                        return;
                    };
                    if moved {
                        return;
                    }
                    let number: String = start_text.chars().filter(|c| "0123456789.,-−+".contains(*c)).collect();
                    let field = cx.new(|cx| InputState::new(window, cx).default_value(number));
                    field.update(cx, |f, cx| {
                        f.focus(window, cx);
                        f.select_all(window, cx);
                    });
                    let (done, typed) = (end.clone(), typed.clone());
                    let take = window.subscribe(&field, cx, move |field, e: &InputEvent, window, cx| {
                        if !matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                            return;
                        }
                        let text = field.read(cx).value();
                        let open = done.update(cx, |s, cx| {
                            cx.notify();
                            s.field.take().is_some()
                        });
                        if open && matches!(e, InputEvent::PressEnter { .. }) {
                            window.blur(cx); // the field is gone, and keys must not go to it
                        }
                        if let (true, Some(v)) = (open, parse(&text)) {
                            typed((v as f32).clamp(low, high), cx);
                        }
                    });
                    end.update(cx, |s, _| s.field = Some((field, take)));
                },
            ))
            .test_support()
    }
}

// ------------------------------------------------------------------ menus

/// Something of our own looks that opens a menu of the kit.
#[derive(IntoElement)]
pub struct Trigger {
    base: Stateful<Div>,
    hint: Option<&'static str>,
    open: bool,
}

impl Trigger {
    pub fn new(base: Stateful<Div>) -> Self {
        Self { base, hint: None, open: false }
    }

    /// Shown while the mouse rests on it, but never over the open menu.
    pub fn hint(mut self, text: &'static str) -> Self {
        self.hint = Some(text);
        self
    }
}

impl Selectable for Trigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }
    fn is_selected(&self) -> bool {
        self.open
    }
}

impl Styled for Trigger {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl InteractiveElement for Trigger {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl DropdownMenu for Trigger {}

impl RenderOnce for Trigger {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let raised = pal(cx).hover;
        let hint = self.hint.filter(|_| !self.open);
        self.base.when(self.open, |d| d.bg(raised)).when_some(hint, |d, text| d.tooltip(tip(text)))
    }
}

/// One line of text at a place of our own choosing.
pub fn shape(s: impl Into<SharedString>, size: f32, strong: bool, color: Hsla, window: &Window) -> ShapedLine {
    let s = s.into();
    let weight = if strong { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
    let run = TextRun {
        len: s.len(),
        font: Font { weight, ..font(FONT) },
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(s, px(size), &[run], None)
}

/// Paints it with its middle at `at`, or its right or left end when `side` is 1 or -1.
pub fn write_at(text: &ShapedLine, at: Point<Pixels>, side: i32, window: &mut Window, cx: &mut App) {
    let x = match side {
        0 => at.x - text.width() / 2.0,
        1 => at.x - text.width(),
        _ => at.x,
    };
    let height = px(16.);
    _ = text.paint(point(x, at.y - height / 2.0), height, TextAlign::Left, None, window, cx);
}

#[cfg(test)]
mod tests {
    // Not everything: GPUI has a `test` of its own.
    use super::{Assets, Icon};
    use gpui_kit::AssetSource as _;

    #[test]
    fn every_icon_has_a_picture() {
        for icon in Icon::all() {
            let file = Assets.load(&icon.file()).unwrap().expect("no picture");
            assert!(std::str::from_utf8(&file).unwrap().contains(icon.path()), "{icon:?}");
        }
        assert!(Assets.load("simpleeq/nothing.svg").unwrap().is_none());
    }
}
