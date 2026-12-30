//! Corrections for known headphone models, from the results of the AutoEq project.
//!
//! The data is made by `scripts/headphones.py`, which also describes how it is packed.

use simpleeq_core::biquad::FilterKind;
use simpleeq_core::model::Profile;
use std::sync::LazyLock;

const DATA: &str = include_str!("../data/headphones.txt");
/// Base64 digits of one filter.
const DIGITS: usize = 6;

#[derive(Clone, Copy, Debug)]
pub struct Headphone {
    pub name: &'static str,
    /// Who measured it.
    pub source: &'static str,
    filters: &'static str,
}

/// Every model in the order of names, with the form of the name that is searched.
static ALL: LazyLock<Vec<(String, Headphone)>> = LazyLock::new(|| {
    let entry = |line: &'static str| {
        let mut parts = line.split('\t');
        let h = Headphone { name: parts.next()?, source: parts.next()?, filters: parts.next()? };
        Some((plain(h.name), h))
    };
    DATA.lines().filter(|l| !l.starts_with('#')).filter_map(entry).collect()
});

pub fn count() -> usize {
    ALL.len()
}

/// Models whose name has every word of `text`: first those that start with it, then the shortest.
pub fn search(text: &str, most: usize) -> Vec<Headphone> {
    let words: Vec<String> = text.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let start = words.concat();
    let mut found: Vec<_> = ALL
        .iter()
        .filter(|(name, _)| words.iter().all(|w| name.contains(w.as_str())))
        .map(|(name, h)| (!name.starts_with(&start), h.name.chars().count(), h))
        .collect();
    // The sort is stable, so equal ones stay in the order of names.
    found.sort_by_key(|&(later, length, _)| (later, length));
    found.into_iter().take(most).map(|(_, _, h)| *h).collect()
}

impl Headphone {
    pub fn profile(&self) -> Profile {
        let mut p =
            Profile { name: self.name.into(), auto_preamp: true, preamp_db: 0.0, limiter: true, ..Default::default() };
        for (kind, freq, gain_db, q) in self.filters.as_bytes().chunks(DIGITS).filter_map(unpack) {
            p.add_band(kind, freq, gain_db, q);
        }
        p.sanitize();
        p
    }
}

/// Small letters without spaces, hyphens and the accents that occur in names of makers.
fn plain(text: &str) -> String {
    let letters = text.chars().flat_map(char::to_lowercase);
    letters
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '\u{2010}'..='\u{2015}'))
        .map(|c| match c {
            'à'..='å' => 'a',
            'ç' => 'c',
            'è'..='ë' => 'e',
            'ì'..='ï' => 'i',
            'ñ' => 'n',
            'ò'..='ö' | 'ø' => 'o',
            'ù'..='ü' => 'u',
            _ => c,
        })
        .collect()
}

fn unpack(digits: &[u8]) -> Option<(FilterKind, f32, f32, f32)> {
    if digits.len() != DIGITS {
        return None;
    }
    let number = digits.iter().try_fold(0u64, |n, d| {
        let value = match d {
            b'A'..=b'Z' => d - b'A',
            b'a'..=b'z' => d - b'a' + 26,
            b'0'..=b'9' => d - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        Some(n << 6 | value as u64)
    })?;
    let bits = |shift: u32, count: u32| (number >> shift & ((1 << count) - 1)) as f32;
    let kind = FilterKind::from_u32((number >> 34) as u32).filter(|k| k.uses_gain())?;
    Some((kind, bits(19, 15), (bits(10, 9) - 256.0) / 10.0, bits(0, 10) / 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<&'static str> {
        search(text, 1000).iter().map(|h| h.name).collect()
    }

    #[test]
    fn every_entry_is_a_valid_profile() {
        let lines = DATA.lines().filter(|l| !l.starts_with('#')).count();
        assert_eq!(count(), lines);
        assert!(count() > 5000);
        for (_, h) in ALL.iter() {
            let p = h.profile();
            assert!((1..=10).contains(&p.bands.len()), "{}", h.name);
            assert_eq!(p.bands.len() * DIGITS, h.filters.len(), "{}", h.name);
            assert_eq!((p.name.as_str(), p.auto_preamp, p.preamp_db, p.limiter), (h.name, true, 0.0, true));
            assert!(!h.source.is_empty());

            let mut raw = Profile::default();
            for (kind, freq, gain_db, q) in h.filters.as_bytes().chunks(DIGITS).filter_map(unpack) {
                raw.add_band(kind, freq, gain_db, q);
            }
            assert_eq!(raw.bands, p.bands, "{} was out of range", h.name);
        }
    }

    #[test]
    fn curves_stay_reasonable() {
        for (_, h) in ALL.iter() {
            let peak = h.profile().peak_db(48_000.0);
            assert!(peak < 20.5, "{} reaches {peak} dB", h.name);
        }
    }

    #[test]
    fn names_are_unique_and_sorted() {
        let lower: Vec<String> = ALL.iter().map(|(_, h)| h.name.to_lowercase()).collect();
        assert!(lower.windows(2).all(|w| w[0] < w[1]));
        let mut plain: Vec<&String> = ALL.iter().map(|(name, _)| name).collect();
        plain.sort();
        assert!(plain.windows(2).all(|w| w[0] != w[1]));
    }

    #[test]
    fn numbers_are_the_ones_of_autoeq() {
        // Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70, Filter 2: ON HSC Fc 10000 Hz Gain -20.0 dB Q 6.00
        let pack = |kind: u64, freq: u64, gain: u64, q: u64| -> Vec<u8> {
            let n = kind << 34 | freq << 19 | gain << 10 | q;
            let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            (0..6).rev().map(|i| digits[(n >> (6 * i) & 63) as usize]).collect()
        };
        assert_eq!(unpack(&pack(1, 105, 256 + 55, 70)), Some((FilterKind::LowShelf, 105.0, 5.5, 0.7)));
        assert_eq!(unpack(&pack(2, 10_000, 256 - 200, 600)), Some((FilterKind::HighShelf, 10_000.0, -20.0, 6.0)));
    }

    #[test]
    fn odd_data_is_skipped() {
        for text in ["", "AAA", "??????", "//////", "привіт"] {
            let p = Headphone { name: "x", source: "y", filters: text }.profile();
            assert!(p.bands.is_empty(), "{text}");
        }
    }

    #[test]
    fn finds_common_models() {
        for text in [
            "Apple EarPods",
            "Apple AirPods (2nd generation)",
            "Apple AirPods Pro",
            "Sony WH-1000XM4",
            "Sony WH-1000XM5",
            "HyperX Cloud II",
            "Logitech G Pro X",
            "SteelSeries Arctis 7+",
            "SteelSeries Arctis Nova Pro",
            "Sennheiser HD 600",
            "Audio-Technica ATH-M50x",
            "Beyerdynamic DT 770 Pro",
            "Samsung Galaxy Buds",
        ] {
            assert_eq!(names(text).first(), Some(&text));
        }
    }

    #[test]
    fn spelling_does_not_matter() {
        for text in ["wh1000xm4", "WH-1000XM4", "wh 1000 xm4", "xm4 sony", "  Sony-WH1000 xm4 "] {
            assert!(names(text).contains(&"Sony WH-1000XM4"), "{text}");
        }
        assert_eq!(names("sony wh1000xm4")[0], "Sony WH-1000XM4");
        assert_eq!(names("dt770pro")[0], "Beyerdynamic DT 770 Pro");
        assert!(names("rode nth").iter().any(|n| n.starts_with("RØDE")));
        assert!(names("sony wh1000xm4 nothing").is_empty());
    }

    #[test]
    fn best_matches_come_first() {
        let found = names("sennheiser hd");
        assert!(found.windows(2).all(|w| w[0].chars().count() <= w[1].chars().count()));
        // "Pro" starts some names and only occurs in others.
        let found = names("pro");
        let first_other = found.iter().position(|n| !n.to_lowercase().starts_with("pro")).unwrap();
        assert!(found[first_other..].iter().all(|n| !n.to_lowercase().starts_with("pro")));
        assert_eq!(search("sony", 3).len(), 3);
    }

    #[test]
    fn nothing_typed_finds_nothing() {
        for text in ["", "   ", "-", " - \t"] {
            assert!(search(text, 10).is_empty());
        }
        assert!(search("sony", 0).is_empty());
    }

    #[test]
    #[ignore = "a measurement, run it in release"]
    fn cost_of_search() {
        let start = std::time::Instant::now();
        let models = count();
        println!("COST first use {} us, {models} models", start.elapsed().as_micros());
        for text in ["s", "sony", "wh1000xm4", "beyerdynamic dt 770 pro 80", "nothing like this"] {
            let start = std::time::Instant::now();
            for _ in 0..200 {
                std::hint::black_box(search(std::hint::black_box(text), 20));
            }
            println!("COST search {:.0} us ({text})", start.elapsed().as_secs_f64() * 1e6 / 200.0);
        }
    }
}
