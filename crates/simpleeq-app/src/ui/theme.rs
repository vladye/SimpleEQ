//! The black and the white look, for our own drawing and for the components of the kit.

use super::design::{Hex, design};
use crate::i18n::t;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
use gpui_kit::{App, Background, Global, Hsla, linear_color_stop, linear_gradient, px, rgb, white};

pub const FONT: &str = "Segoe UI";

#[derive(Clone, Copy)]
pub struct Palette {
    pub light: bool,
    /// The graph and whatever is open to it.
    pub stage: Hsla,
    /// Everything around the graph.
    pub frame: Hsla,
    pub raised: Hsla,
    pub hover: Hsla,
    pub press: Hsla,
    /// The chosen part of a choice.
    pub pill: Hsla,
    pub line: Hsla,
    pub edge: Hsla,
    pub grid: Hsla,
    pub zero: Hsla,
    pub ink: Hsla,
    pub on_ink: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub off: Hsla,
    /// The sound after SimpleEQ.
    pub after: Hsla,
    pub added: Hsla,
    pub before: Hsla,
    pub warn: Hsla,
    pub bad: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
}

/// From one colour at the top to another at the bottom.
pub fn shade(top: Hsla, bottom: Hsla) -> Background {
    linear_gradient(180.0, linear_color_stop(top, 0.0), linear_color_stop(bottom, 1.0))
}

pub fn lighter(c: Hsla, by: f32) -> Hsla {
    Hsla { l: (c.l + by).clamp(0.0, 1.0), ..c }
}

impl Global for Palette {}

/// Codes in the settings. The first one is also used when nothing was chosen.
pub const THEMES: [&str; 2] = ["night", "day"];

/// The looks of older versions that are gone become the black one.
pub fn known(code: &str) -> &'static str {
    THEMES.into_iter().find(|t| *t == code).unwrap_or(THEMES[0])
}

pub fn theme_name(code: &str) -> &'static str {
    if known(code) == "day" { t("Біла", "White", "Белая") } else { t("Чорна", "Black", "Чёрная") }
}

pub fn palette(code: &str) -> Palette {
    let design = design();
    let light = known(code) == "day";
    let from = if light { &design.day } else { &design.night };
    let c = |hex: Hex| Hsla::from(rgb(hex.0));
    Palette {
        light,
        stage: c(from.stage),
        frame: c(from.frame),
        raised: c(from.raised),
        hover: c(from.hover),
        press: c(from.press),
        pill: c(from.pill),
        line: c(from.line),
        edge: c(from.edge),
        grid: c(from.grid),
        zero: c(from.zero),
        ink: c(from.ink),
        on_ink: c(from.on_ink),
        muted: c(from.muted),
        faint: c(from.faint),
        off: c(from.off),
        after: c(from.after),
        added: c(from.added),
        before: c(from.before),
        warn: c(from.warn),
        bad: c(from.bad),
        accent: c(from.accent),
        on_accent: c(from.on_accent),
    }
}

pub fn pal(cx: &App) -> Palette {
    *cx.global::<Palette>()
}

/// Red, green and blue as Windows wants them for the frame of a window.
pub fn bytes(c: Hsla) -> [u8; 3] {
    let c = c.to_rgb();
    [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8)
}

/// Can be called at any time; every window redraws itself.
pub fn apply(code: &str, cx: &mut App) {
    let p = palette(code);
    cx.set_global(p);
    // The mode first, in a call of its own: it loads the whole default palette of the kit.
    if cx.theme().is_dark() == p.light {
        Theme::change(if p.light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
    }
    Theme::update(cx, |t| {
        t.font_family = FONT.into();
        t.font_size = px(15.); // the unit of the kit; its small texts become 13
        t.radius = px(6.);
        t.radius_lg = px(10.);
        let k = &mut t.colors;
        k.background = p.stage;
        k.foreground = p.ink;
        k.border = p.line;
        k.input = p.edge;
        k.ring = p.ink;
        k.caret = p.ink;
        k.selection = p.after.opacity(0.35);
        k.muted = p.raised;
        k.muted_foreground = p.faint;
        k.accent = p.raised;
        k.accent_foreground = p.ink;
        k.popover = p.frame;
        k.popover_foreground = p.ink;
        k.title_bar = p.frame;
        k.title_bar_border = p.frame;
        (k.primary, k.primary_foreground) = (p.accent, p.on_accent);
        (k.secondary, k.secondary_hover, k.secondary_active) = (p.raised, p.hover, p.press);
        k.secondary_foreground = p.ink;
        k.danger = p.bad;
        k.scrollbar = gpui_kit::transparent_black();
        k.scrollbar_thumb = p.faint.opacity(0.4);
        k.scrollbar_thumb_hover = p.faint.opacity(0.7);
        k.switch_thumb = white();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light_of(c: Hsla) -> f32 {
        let part = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let c = c.to_rgb();
        0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (a, b) = (light_of(a), light_of(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_text_can_be_read() {
        for look in THEMES {
            let p = palette(look);
            for (name, text, back) in [
                ("ink on stage", p.ink, p.stage),
                ("ink on press", p.ink, p.press),
                ("ink on pill", p.ink, p.pill),
                ("muted on frame", p.muted, p.frame),
                ("muted on raised", p.muted, p.raised),
                ("faint on stage", p.faint, p.stage),
                ("faint on frame", p.faint, p.frame),
                ("button", p.on_accent, p.accent),
                ("tag", p.on_ink, p.ink),
                ("warning", p.warn, p.frame),
                ("error", p.bad, p.frame),
                ("after on frame", p.after, p.frame),
            ] {
                assert!(contrast(text, back) >= 4.5, "{name}, {look}: {:.2}", contrast(text, back));
            }
        }
    }
}
