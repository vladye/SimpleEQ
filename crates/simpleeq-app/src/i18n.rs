//! Interface language. Both texts sit next to each other where they are used.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Language {
    Ukrainian,
    English,
    Russian,
}

impl Language {
    /// Each with its code in the settings and its own name for itself.
    pub const ALL: [(Language, &'static str, &'static str); 3] = [
        (Language::Ukrainian, "uk", "Українська"),
        (Language::English, "en", "English"),
        (Language::Russian, "ru", "Русский"),
    ];
}

static CURRENT: AtomicU8 = AtomicU8::new(Language::English as u8);

/// `code` is one of those in `Language::ALL`, or empty for the Windows language.
pub fn set_language(code: &str) {
    let known = Language::ALL.iter().find(|l| l.1 == code).map(|l| l.0);
    // SAFETY: no arguments, no preconditions.
    let windows = || match unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3FF {
        0x22 => Language::Ukrainian,
        0x19 => Language::Russian,
        _ => Language::English,
    };
    CURRENT.store(known.unwrap_or_else(windows) as u8, Relaxed);
}

pub fn language() -> Language {
    let now = CURRENT.load(Relaxed);
    Language::ALL.iter().map(|l| l.0).find(|l| *l as u8 == now).unwrap_or(Language::English)
}

/// Every text has all languages side by side, so none can be forgotten.
pub fn t(uk: &'static str, en: &'static str, ru: &'static str) -> &'static str {
    match language() {
        Language::Ukrainian => uk,
        Language::English => en,
        Language::Russian => ru,
    }
}

/// Number with the decimal mark of the current language.
pub fn num(v: f32, decimals: usize) -> String {
    // Avoids "-0,0".
    let v = if v.abs() < 0.5 * 10f32.powi(-(decimals as i32)) { 0.0 } else { v };
    let s = format!("{v:.decimals$}");
    let s = s.replace('-', "\u{2212}");
    if language() == Language::English { s } else { s.replace('.', ",") }
}

pub fn db(v: f32) -> String {
    let text = num(v, 1);
    let sign = if v >= 0.05 { "+" } else { "" };
    format!("{sign}{text} {}", t("дБ", "dB", "дБ"))
}

pub fn hz(v: f32) -> String {
    if v >= 1000.0 {
        format!("{} {}", num(v / 1000.0, if v >= 10_000.0 { 1 } else { 2 }), t("кГц", "kHz", "кГц"))
    } else {
        format!("{} {}", num(v, if v < 100.0 { 1 } else { 0 }), t("Гц", "Hz", "Гц"))
    }
}

/// Accepts "1,5", "1.5k", "2 кГц", "440 Hz".
pub fn parse_number(s: &str) -> Option<f64> {
    let s = s.trim().to_lowercase().replace(',', ".").replace('−', "-");
    let end = s.find(|c: char| !(c.is_ascii_digit() || "+-.".contains(c))).unwrap_or(s.len());
    let unit = s[end..].trim();
    let scale = if unit.starts_with('k') || unit.starts_with('к') { 1000.0 } else { 1.0 };
    s[..end].parse::<f64>().ok().map(|v| v * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_the_way_people_type_them() {
        assert_eq!(parse_number("1,5"), Some(1.5));
        assert_eq!(parse_number("1.5k"), Some(1500.0));
        assert_eq!(parse_number("2 кГц"), Some(2000.0));
        assert_eq!(parse_number("440 Hz"), Some(440.0));
        assert_eq!(parse_number("абв"), None);
    }
}
