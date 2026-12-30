//! The big graph and the level meters: the parts that move with the sound.

use super::Core;
use super::design::{design, text as letters};
use super::parts::{shape, stroke, tip, write_at};
use super::theme::{Palette, pal, shade};
use crate::graph::{self, Point as At, Sound, View};
use crate::i18n::{db, hz, num, t};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::*;
use simpleeq_core::biquad::FilterKind;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

/// Room for the numbers and the legend.
const LEFT: f32 = 44.0;
const TOP: f32 = 34.0;
const BOTTOM: f32 = 26.0;

pub struct Plot {
    core: Core,
    drawn: Instant,
    /// Point under the pointer.
    hot: Option<u32>,
    /// Frames that were really painted, for measuring.
    pub frames: Rc<Cell<u32>>,
}

/// Everything one picture needs, so that nothing is borrowed while painting.
struct Picture {
    view: View,
    sound: Sound,
    left: Vec<At>,
    right: Option<Vec<At>>,
    /// What single points do, with their numbers: the chosen one, or all where they have colours.
    own: Vec<Vec<At>>,
    nodes: Vec<Node>,
    label: Option<(At, String, String)>,
    loudness: [f32; 2],
    on: bool,
    compare: bool,
    empty: bool,
}

struct Node {
    at: At,
    /// Height of the curve there.
    curve: f32,
    chosen: bool,
    hot: bool,
    on: bool,
}

fn to(p: At) -> Point<Pixels> {
    point(px(p.0), px(p.1))
}

fn from(p: Point<Pixels>) -> At {
    (p.x / px(1.), p.y / px(1.))
}

/// Smooth curve through all points.
fn smooth(path: &mut PathBuilder, p: &[Point<Pixels>]) {
    for i in 0..p.len() - 1 {
        let (a, b, c, d) = (p[i.saturating_sub(1)], p[i], p[i + 1], p[(i + 2).min(p.len() - 1)]);
        path.cubic_bezier_to(c, b + (c - a) * (1.0 / 6.0), c - (d - b) * (1.0 / 6.0));
    }
}

fn draw_line(points: &[At], width: f32, color: impl Into<Background>, window: &mut Window) {
    let points: Vec<_> = points.iter().copied().map(to).collect();
    let mut path = stroke(width);
    path.move_to(points[0]);
    smooth(&mut path, &points);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The area between a line and a straight one below or above it.
fn draw_area(points: &[At], base: f32, color: impl Into<Background>, window: &mut Window) {
    let points: Vec<_> = points.iter().copied().map(to).collect();
    let mut path = PathBuilder::fill();
    path.move_to(point(points[0].x, px(base)));
    path.line_to(points[0]);
    smooth(&mut path, &points);
    path.line_to(point(points[points.len() - 1].x, px(base)));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Colours the places where `upper` runs above `lower`.
fn draw_between(upper: &[At], lower: &[At], color: Hsla, window: &mut Window) {
    let above = |i: usize| lower[i].1 - upper[i].1 > 0.3;
    let mut i = 0;
    while i < upper.len() {
        if !above(i) {
            i += 1;
            continue;
        }
        let start = i.saturating_sub(1);
        while i < upper.len() && above(i) {
            i += 1;
        }
        let end = i.min(upper.len() - 1);
        let mut path = PathBuilder::fill();
        path.move_to(to(upper[start]));
        upper[start + 1..=end].iter().for_each(|p| path.line_to(to(*p)));
        lower[start..=end].iter().rev().for_each(|p| path.line_to(to(*p)));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

fn dash(points: &[At], width: f32, color: Hsla, window: &mut Window) {
    for piece in points.chunks(8) {
        let piece = &piece[..piece.len().min(5)];
        if piece.len() > 1 {
            draw_line(piece, width, color, window);
        }
    }
}

impl Plot {
    pub fn new(core: Core) -> Self {
        Self { core, drawn: Instant::now(), hot: None, frames: Rc::default() }
    }

    fn picture(&mut self, b: Bounds<Pixels>, cx: &mut App) -> Picture {
        let dt = self.drawn.elapsed().as_secs_f32().min(0.1);
        self.drawn = Instant::now();
        let hot = self.hot;
        self.core.update(cx, |m, _| {
            let kind = m.kind;
            let m = &mut *m;
            m.graph.follow_scale(m.settings[kind].profile(), dt);
            let (x, y) = from(b.origin);
            let (w, h) = (b.size.width / px(1.), b.size.height / px(1.));
            let view = m.graph.view(x + LEFT, y + TOP, w - LEFT, h - TOP - BOTTOM);
            let sound = m.sound(&view, dt);
            let (on, profile, chosen) = (m.settings[kind].enabled, m.profile(), m.graph.selected);
            let compare = m.compare[kind.i()];
            let held = m.graph.dragging();
            let node = |b: &simpleeq_core::model::Band| Node {
                at: view.node(b),
                curve: graph::curve_at(&view, profile, b),
                chosen: Some(b.slot) == chosen,
                hot: Some(b.slot) == held.or(hot),
                on: on && b.enabled,
            };
            let named = profile.bands.iter().find(|b| Some(b.slot) == held.or(hot));
            Picture {
                left: graph::response(&view, profile, 0),
                right: graph::is_split(profile).then(|| graph::response(&view, profile, 1)),
                own: (profile.bands.iter())
                    .filter(|b| on && !compare && b.enabled && Some(b.slot) == chosen)
                    .map(|b| graph::own_response(&view, b))
                    .collect(),
                nodes: profile.bands.iter().map(node).collect(),
                label: named.map(|b| {
                    let first = if b.kind.uses_gain() { db(b.gain_db) } else { graph::kind_name(b.kind).into() };
                    (view.node(b), first, format!("{}   Q {}", hz(b.freq), num(b.q, 2)))
                }),
                loudness: m.graph.loudness(),
                empty: profile.bands.is_empty(),
                view,
                sound,
                on,
                compare,
            }
        })
    }

    fn press(&mut self, view: View, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let at = from(e.position);
        self.core.update(cx, |m, cx| {
            let m = &mut *m;
            let p = m.settings[m.kind].profile_mut();
            if e.button == MouseButton::Left && e.click_count == 2 {
                m.graph.double_click(&view, p, at);
            } else {
                m.graph.press(&view, p, at);
                if e.button != MouseButton::Left {
                    m.graph.release();
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    fn moved(&mut self, view: View, e: &MouseMoveEvent, over: bool, cx: &mut Context<Self>) {
        let at = from(e.position);
        let hot = self.core.update(cx, |m, cx| {
            let m = &mut *m;
            if m.graph.dragging().is_some() {
                if e.pressed_button == Some(MouseButton::Left) {
                    m.graph.drag_to(&view, m.settings[m.kind].profile_mut(), at, e.modifiers.shift);
                } else {
                    m.graph.release(); // the button went up where nobody told us
                }
                cx.notify();
            }
            if over { m.graph.hit(&view, m.settings[m.kind].profile(), at) } else { None }
        });
        if self.hot != hot {
            self.hot = hot;
            cx.notify();
        }
    }
}

impl Render for Plot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let paint = move |b: Bounds<Pixels>, hit: Hitbox, window: &mut Window, cx: &mut App| {
            let Some(plot) = this.upgrade() else { return };
            let picture = plot.update(cx, |plot, cx| {
                plot.frames.set(plot.frames.get() + 1);
                plot.picture(b, cx)
            });
            window.with_content_mask(Some(ContentMask { bounds: b }), |window| draw(&picture, b, window, cx));

            // These live for one frame, so they always know the present size.
            let view = picture.view;
            let dragging = plot.read(cx).core.read(cx).graph.dragging().is_some();
            let style = match (dragging, plot.read(cx).hot.is_some()) {
                (true, _) => CursorStyle::ClosedHand,
                (_, true) => CursorStyle::OpenHand,
                _ => CursorStyle::Arrow,
            };
            window.set_cursor_style(style, &hit);
            let (t, h) = (this.clone(), hit.clone());
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && h.is_hovered(window) {
                    _ = t.update(cx, |p, cx| p.press(view, e, cx));
                }
            });
            let (t, h) = (this.clone(), hit.clone());
            // A drag goes on outside the graph and outside the window.
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase.bubble() {
                    let over = h.is_hovered(window);
                    _ = t.update(cx, |p, cx| p.moved(view, e, over, cx));
                }
            });
            let t = this.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase.bubble() && dragging {
                    _ = t.update(cx, |p, cx| p.core.update(cx, |m, cx| (m.graph.release(), cx.notify())));
                }
            });
            let t = this.clone();
            window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                if phase.bubble() && hit.should_handle_scroll(window) {
                    let lines = e.delta.pixel_delta(px(20.)).y / px(20.);
                    let at = from(e.position);
                    _ = t.update(cx, |p, cx| {
                        p.core.update(cx, |m, cx| {
                            let m = &mut *m;
                            m.graph.wheel(&view, m.settings[m.kind].profile_mut(), at, lines);
                            cx.notify();
                        })
                    });
                }
            });
        };
        let core = self.core.clone();
        // What is drawn has no parts of its own to rest the pointer on, so these lie over the legend and
        // the two scales. They take no press away from the graph.
        let legend = t(
            "Тонка лінія: звук до SimpleEQ. Заливка: звук після. Товста крива: що еквалайзер додає і прибирає на кожній частоті. Точку тягни мишкою, подвійний клік на графіку додає нову",
            "Thin line: the sound before SimpleEQ. Filled area: the sound after. Thick curve: what the equalizer adds and takes away at each frequency. Drag a point; a double click on the graph adds one",
            "Тонкая линия: звук до SimpleEQ. Заливка: звук после. Толстая кривая: что эквалайзер добавляет и убирает на каждой частоте. Точку тяни мышкой, двойной щелчок на графике добавляет новую",
        );
        let levels = t(
            "На скільки децибелів крива робить звук голоснішим (плюс) чи тихішим (мінус). 0 означає без змін",
            "By how many decibels the curve makes the sound louder (plus) or quieter (minus). 0 is no change",
            "На сколько децибел кривая делает звук громче (плюс) или тише (минус). 0 значит без изменений",
        );
        let pitches = t(
            "Частота в герцах. Ліворуч бас, посередині голос, праворуч верхи й свист",
            "Frequency in hertz. Bass on the left, the voice in the middle, treble and hiss on the right",
            "Частота в герцах. Слева бас, посередине голос, справа верха и свист",
        );
        div()
            .id("graph")
            .test_support()
            .relative()
            .size_full()
            .child(canvas(|b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal), paint).size_full())
            .child(over("graph-legend", legend).left(px(LEFT)).top_0().w(px(300.)).h(px(TOP - 8.)))
            .child(over("graph-levels", levels).left_0().top(px(TOP)).bottom(px(BOTTOM)).w(px(LEFT - 6.)))
            .child(over("graph-pitches", pitches).left(px(LEFT)).right_0().bottom_0().h(px(BOTTOM - 6.)))
            .context_menu(move |menu, _, cx| {
                let m = core.read(cx);
                let Some(band) = m.profile().bands.iter().find(|b| Some(b.slot) == m.graph.selected).cloned() else {
                    return menu;
                };
                let change = |f: fn(&mut simpleeq_core::model::Band, FilterKind), kind: FilterKind| {
                    let (core, slot) = (core.clone(), band.slot);
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        core.update(cx, |m, cx| {
                            if let Some(b) = m.profile_mut().bands.iter_mut().find(|b| b.slot == slot) {
                                f(b, kind);
                            }
                            cx.notify();
                        })
                    }
                };
                let menu = FilterKind::ALL.into_iter().fold(menu.min_w(px(190.)), |menu, k| {
                    let item = PopupMenuItem::new(graph::kind_name(k)).checked(k == band.kind);
                    menu.item(item.on_click(change(|b, k| b.kind = k, k)))
                });
                let name = if band.enabled {
                    t("Вимкнути точку", "Turn off", "Выключить точку")
                } else {
                    t("Увімкнути точку", "Turn on", "Включить точку")
                };
                let remove = core.clone();
                menu.separator()
                    .item(PopupMenuItem::new(name).on_click(change(|b, _| b.enabled = !b.enabled, band.kind)))
                    .item(PopupMenuItem::new(t("Видалити", "Delete", "Удалить")).on_click(move |_, _, cx| {
                        remove.update(cx, |m, cx| {
                            m.remove_point();
                            cx.notify();
                        })
                    }))
            })
    }
}

fn draw(pic: &Picture, b: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let p = pal(cx);
    let v = &pic.view;
    window.paint_quad(fill(b, p.stage));
    let thin = px(1.0 / window.scale_factor());
    for (f, big) in View::frequencies().into_iter().filter(|f| f.1) {
        debug_assert!(big);
        let x = window.pixel_snap(px(v.x(f)));
        window.paint_quad(fill(Bounds::new(point(x, px(v.top)), size(thin, px(v.height))), p.grid));
        let name = if f >= 1e3 { format!("{}{}", f / 1e3, t("к", "k", "к")) } else { format!("{f}") };
        write_at(&shape(name, letters().scale, false, p.faint, window), point(x, b.bottom() - px(12.)), 0, window, cx);
    }
    for level in v.levels() {
        let y = window.pixel_snap(px(v.y(level)));
        let color = if level == 0.0 { p.zero } else { p.grid };
        window.paint_quad(fill(Bounds::new(point(px(v.left), y), size(px(v.width), thin)), color));
        let name = if level > 0.0 { format!("+{level}") } else { format!("{level}").replace('-', "−") };
        write_at(&shape(name, letters().scale, false, p.faint, window), point(b.left() + px(34.), y), 1, window, cx);
    }

    let plot = Bounds::new(point(px(v.left), px(v.top - 6.)), size(px(v.width), px(v.height + 6.)));
    window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
        draw_sound(pic, &p, window);
        let ink = if pic.on { p.ink } else { p.faint };
        if pic.on && !pic.compare {
            let tint = if p.light { p.accent.opacity(0.07) } else { p.ink.opacity(0.05) };
            draw_area(&pic.left, v.y(0.0), tint, window);
        }
        for own in &pic.own {
            draw_area(own, v.y(0.0), p.accent.opacity(0.12), window);
        }
        for n in pic.nodes.iter().filter(|n| n.on && (n.curve - n.at.1).abs() > 14.0) {
            let (top, end) = (n.curve.min(n.at.1), n.curve.max(n.at.1));
            window.paint_quad(fill(Bounds::new(point(px(n.at.0), px(top)), size(px(1.), px(end - top))), p.faint));
        }
        if let Some(right) = &pic.right {
            dash(right, 1.8, ink.opacity(0.8), window);
        }
        if pic.on {
            draw_line(&pic.left, 5.0, p.stage.opacity(0.55), window);
        }
        let width = design().curve.line;
        draw_line(&pic.left, if pic.on { width } else { width * 0.67 }, ink, window);
    });

    for (i, n) in pic.nodes.iter().enumerate() {
        draw_node(i, n, &p, window, cx);
    }
    draw_legend(pic, b, &p, window, cx);
    if let Some((at, first, second)) = &pic.label {
        draw_label(*at, first, second, b, &p, window, cx);
    }
    if pic.empty {
        let at = point(px(v.left + v.width / 2.), px(v.top + v.height * 0.2));
        let text = t(
            "Двічі клацни тут, щоб додати точку",
            "Double-click here to add a point",
            "Дважды щёлкни здесь, чтобы добавить точку",
        );
        write_at(&shape(text, 15., true, p.ink, window), at, 0, window, cx);
        let text = t(
            "Тягни її вгору, щоб зробити гучніше, і вниз, щоб тихіше",
            "Drag it up to make it louder and down to make it quieter",
            "Тяни её вверх, чтобы сделать громче, и вниз, чтобы тише",
        );
        write_at(&shape(text, letters().body, false, p.muted, window), at + point(px(0.), px(23.)), 0, window, cx);
    }
    if pic.right.is_some() {
        let text = t("ліва: лінія, права: пунктир", "left: solid, right: dashed", "левая: линия, правая: пунктир");
        let at = point(b.right() - px(12.), b.top() + px(12.));
        write_at(&shape(text, letters().small, false, p.muted, window), at, 1, window, cx);
    }
}

fn draw_sound(pic: &Picture, p: &Palette, window: &mut Window) {
    let (v, before, after) = (&pic.view, &pic.sound.before, &pic.sound.after);
    if !pic.on {
        draw_area(before, v.bottom(), p.before.opacity(0.16), window);
        draw_line(before, 1.0, p.before, window);
        return;
    }
    // The gradient belongs to the whole plot, but GPUI stretches it over the shape. So the colour at
    // the top of the shape is worked out, or it would flicker with every loud moment.
    let (strong, weak) = if p.light { (0.34, 0.10) } else { (0.46, 0.12) };
    let top = after.iter().map(|p| p.1).fold(f32::MAX, f32::min);
    let part = ((v.bottom() - top) / (v.height * 0.7)).clamp(0.0, 1.0);
    let shade = linear_gradient(
        180.0,
        linear_color_stop(p.after.opacity(weak + (strong - weak) * part), 0.0),
        linear_color_stop(p.after.opacity(weak), 1.0),
    );
    draw_area(after, v.bottom(), shade, window);
    if pic.compare {
        draw_between(before, after, p.before.opacity(if p.light { 0.34 } else { 0.38 }), window);
        draw_between(after, before, p.added.opacity(if p.light { 0.5 } else { 0.55 }), window);
    }
    draw_line(
        before,
        if pic.compare { 1.5 } else { 1.0 },
        p.before.opacity(if pic.compare { 1.0 } else { 0.75 }),
        window,
    );
    draw_line(after, design().curve.sound, p.after, window);
}

fn draw_node(i: usize, n: &Node, p: &Palette, window: &mut Window, cx: &mut App) {
    let c = to(n.at);
    let r = design().curve.point + if n.chosen || n.hot { 2. } else { 0. };
    let round = |r: f32| Bounds::centered_at(c, size(px(r * 2.), px(r * 2.)));
    let (color, text) = match (n.on, n.chosen) {
        (false, _) => (p.faint, p.stage),
        (true, true) => (p.accent, p.on_accent),
        (true, false) => (p.ink, p.on_ink),
    };
    if n.chosen {
        window.paint_quad(fill(round(r + 6.), color.opacity(0.28)).corner_radii(px(r + 6.)));
    }
    window.paint_quad(quad(round(r + 2.), px(r + 2.), color, px(2.), p.stage, BorderStyle::Solid));
    write_at(&shape((i + 1).to_string(), letters().small, true, text, window), c, 0, window, cx);
}

fn draw_legend(pic: &Picture, b: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
    let mut at = point(b.left() + px(53.), b.top() + px(12.));
    let names =
        [t("До SimpleEQ", "Before SimpleEQ", "До SimpleEQ"), t("Після SimpleEQ", "After SimpleEQ", "После SimpleEQ")];
    for (i, name) in names.into_iter().enumerate().take(1 + pic.on as usize) {
        let (height, color, radius) = if i == 0 { (2., p.before, 1.) } else { (8., p.after, 2.) };
        let mark = Bounds::new(point(at.x, at.y - px(height / 2.)), size(px(16.), px(height)));
        window.paint_quad(fill(mark, color).corner_radii(px(radius)));
        at.x += px(24.);
        let text = shape(name, letters().small, false, p.muted, window);
        write_at(&text, at, -1, window, cx);
        at.x += text.width();
        if pic.compare {
            let level = pic.loudness[i];
            let level =
                if level < -80.0 { "–".into() } else { format!("{} {}", num(level, 0), t("дБ", "dB", "дБ")) };
            let text = shape(level, letters().small, true, p.ink, window);
            write_at(&text, at + point(px(8.), px(0.)), -1, window, cx);
            at.x += px(8.) + text.width().max(px(44.));
        }
        at.x += px(20.);
    }
}

/// What the point under the pointer is set to.
fn draw_label(at: At, first: &str, second: &str, b: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
    let (first, second) = (
        shape(first.to_owned(), letters().small, true, p.ink, window),
        shape(second.to_owned(), letters().small, false, p.muted, window),
    );
    let width = first.width() + second.width() + px(30.);
    let x = (px(at.0) - width / 2.).clamp(b.left() + px(LEFT), (b.right() - width - px(8.)).max(b.left()));
    let above = px(at.1) - px(24. + 28.);
    let y = if above < b.top() + px(TOP) { px(at.1) + px(24.) } else { above };
    window.paint_quad(fill(Bounds::new(point(x, y), size(width, px(28.))), p.raised).corner_radii(px(6.)));
    let y = y + px(14.);
    write_at(&first, point(x + px(10.), y), -1, window, cx);
    write_at(&second, point(x + px(20.) + first.width(), y), -1, window, cx);
}

/// Level before and after SimpleEQ.
pub struct Levels {
    core: Core,
    drawn: Instant,
}

impl Levels {
    pub fn new(core: Core) -> Self {
        Self { core, drawn: Instant::now() }
    }
}

impl Render for Levels {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dt = self.drawn.elapsed().as_secs_f32();
        self.drawn = Instant::now();
        let (meters, on) = self.core.update(cx, |m, _| {
            m.move_meters(dt);
            (m.meters, m.settings[m.kind].enabled)
        });
        let p = pal(cx);
        let paint = move |b: Bounds<Pixels>, (), window: &mut Window, cx: &mut App| {
            let names = [t("До", "Before", "До"), t("Після", "After", "После")];
            for (i, (name, levels)) in names.into_iter().zip(meters).enumerate() {
                let x = b.left() + px(22. + 60. * i as f32);
                write_at(
                    &shape(name, letters().small, false, p.muted, window),
                    point(x, b.top() + px(8.)),
                    0,
                    window,
                    cx,
                );
                let (top, height) = (b.top() + px(23.), b.size.height - px(23. + 22.));
                for (c, level) in levels.into_iter().enumerate() {
                    let left = x - px(10.5) + px(12. * c as f32);
                    let bar = Bounds::new(point(left, top), size(px(9.), height));
                    window.paint_quad(fill(bar, p.raised).corner_radii(px(3.)));
                    let part = ((level + 48.0) / 48.0).clamp(0.0, 1.0);
                    let live = Bounds::new(point(left, top + height * (1.0 - part)), size(px(9.), height * part));
                    let color = if i == 1 && on { p.after } else { p.before };
                    // Cut out of a full bar, so the lower end stays round.
                    window.with_content_mask(Some(ContentMask { bounds: live }), |window| {
                        window.paint_quad(fill(bar, shade(color, color.opacity(0.65))).corner_radii(px(3.)));
                    });
                }
                let loud = levels[0].max(levels[1]);
                let text = if loud < -80.0 { "–".into() } else { num(loud, 0) };
                let color = if loud > -0.05 { p.bad } else { p.ink };
                write_at(
                    &shape(text, letters().small, true, color, window),
                    point(x, b.bottom() - px(8.)),
                    0,
                    window,
                    cx,
                );
            }
        };
        canvas(|_, _, _| (), paint).w(px(104.)).h_full()
    }
}

/// An unseen place over a part of a picture that says what is drawn there.
fn over(id: &'static str, text: &'static str) -> Stateful<Div> {
    div().id(id).absolute().tooltip(tip(text))
}
