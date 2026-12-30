//! Reads and writes the text format used by Room EQ Wizard, AutoEq and others.

use crate::MAX_BANDS;
use crate::biquad::FilterKind;
use crate::model::{ALL_CHANNELS, Profile};
use std::fmt::Write;

pub struct Imported {
    pub profile: Profile,
    /// Lines that were understood only partly or not at all.
    pub skipped: Vec<String>,
}

pub fn import(name: &str, text: &str) -> Imported {
    // Files from a European locale write "20,0" and "8.000" for eight thousand.
    let comma = text
        .lines()
        .filter(|l| starts_with(l, "filter") || starts_with(l, "preamp"))
        .any(|l| l.as_bytes().windows(3).any(|w| w[0].is_ascii_digit() && w[1] == b',' && w[2].is_ascii_digit()));
    let num = |s: &str| -> Option<f32> {
        let s = if comma { s.replace('.', "").replace(',', ".") } else { s.to_string() };
        let end = s.find(|c: char| !(c.is_ascii_digit() || "+-.".contains(c))).unwrap_or(s.len());
        s[..end].parse().ok()
    };

    let mut p = Profile { name: name.into(), auto_preamp: false, ..Default::default() };
    let mut skipped = Vec::new();
    let mut channels = ALL_CHANNELS;

    for line in text.lines().map(str::trim) {
        let Some((key, rest)) = line.split_once(':') else { continue };
        let key = key.trim().to_ascii_lowercase();
        let words: Vec<&str> = rest.split_whitespace().collect();
        let ok = if line.starts_with('#') {
            true
        } else if key == "preamp" {
            words.first().and_then(|w| num(w)).map(|v| p.preamp_db += v).is_some()
        } else if key == "channel" {
            channels = channel_mask(&words);
            channels != 0
        } else if key == "graphiceq" {
            graphic(&mut p, rest, channels, num)
        } else if key.starts_with("filter") && !key.starts_with("filter settings") {
            filter(&mut p, &words, channels, num)
        } else {
            !matches!(
                key.as_str(),
                "include"
                    | "convolution"
                    | "delay"
                    | "copy"
                    | "device"
                    | "vstplugin"
                    | "loudnesscorrection"
                    | "if"
                    | "eval"
            )
        };
        if !ok {
            skipped.push(line.to_string());
        }
    }
    p.sanitize();
    Imported { profile: p, skipped }
}

fn starts_with(line: &str, word: &str) -> bool {
    line.trim_start().get(..word.len()).is_some_and(|s| s.eq_ignore_ascii_case(word))
}

fn channel_mask(words: &[&str]) -> u32 {
    words.iter().fold(0, |m, w| {
        m | match w.to_ascii_uppercase().as_str() {
            "ALL" => ALL_CHANNELS,
            "L" | "1" => 1,
            "R" | "2" => 2,
            "C" | "3" => 4,
            "SUB" | "LFE" | "4" => 8,
            "RL" | "5" => 16,
            "RR" | "6" => 32,
            "SL" | "7" => 64,
            "SR" | "8" => 128,
            _ => 0,
        }
    })
}

fn filter(p: &mut Profile, words: &[&str], channels: u32, num: impl Fn(&str) -> Option<f32>) -> bool {
    let (Some(state), Some(code)) = (words.first(), words.get(1)) else { return true };
    if code.eq_ignore_ascii_case("none") {
        return true;
    }
    let kind = match code.to_ascii_uppercase().as_str() {
        "PK" | "PEQ" | "MODAL" => FilterKind::Peak,
        "LS" | "LSC" | "LSQ" => FilterKind::LowShelf,
        "HS" | "HSC" | "HSQ" => FilterKind::HighShelf,
        "LP" | "LPQ" => FilterKind::LowPass,
        "HP" | "HPQ" => FilterKind::HighPass,
        "BP" => FilterKind::BandPass,
        "NO" => FilterKind::Notch,
        "AP" => FilterKind::AllPass,
        _ => return false,
    };
    let after = |name: &str| {
        let i = words.iter().position(|w| w.eq_ignore_ascii_case(name))?;
        num(words.get(i + 1)?)
    };
    let Some(freq) = after("Fc") else { return false };
    // "BW Oct 1.5" is another way to write the width.
    let from_octaves = after("Oct").map(|n| {
        let k = 2f32.powf(n);
        k.sqrt() / (k - 1.0).max(1e-3)
    });
    let q = after("Q").or(from_octaves).unwrap_or(if kind == FilterKind::Notch { 30.0 } else { 0.707 });
    if p.add_band(kind, freq, after("Gain").unwrap_or(0.0), q).is_none() {
        return false;
    }
    let band = p.bands.last_mut().expect("just added");
    band.enabled = state.eq_ignore_ascii_case("on");
    band.channels = channels;
    true
}

/// A graphic curve becomes one bell per point, as wide as the gap to its neighbours.
fn graphic(p: &mut Profile, rest: &str, channels: u32, num: impl Fn(&str) -> Option<f32>) -> bool {
    let points: Vec<(f32, f32)> = rest
        .split(';')
        .filter_map(|pt| {
            let mut w = pt.split_whitespace();
            Some((num(w.next()?)?, num(w.next()?)?))
        })
        .collect();
    if points.iter().all(|pt| pt.1 == 0.0) {
        return true;
    }
    if points.len() > MAX_BANDS - p.bands.len() {
        return false;
    }
    for (i, &(f, g)) in points.iter().enumerate() {
        let lo = if i > 0 { points[i - 1].0 } else { f * f / points.get(i + 1).map_or(f * 1.6, |n| n.0) };
        let hi = points.get(i + 1).map_or(f * f / lo.max(1.0), |n| n.0);
        let q = f / ((f * hi).sqrt() - (f * lo).sqrt()).max(1.0);
        if g != 0.0 && p.add_band(FilterKind::Peak, f, g, q).is_some() {
            p.bands.last_mut().expect("just added").channels = channels;
        }
    }
    true
}

pub fn export(p: &Profile) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {} (SimpleEQ)", p.name.replace(['\r', '\n'], " "));
    let _ = writeln!(out, "Preamp: {:.2} dB", p.effective_preamp_db());
    let mut channels = ALL_CHANNELS;
    for (i, b) in p.bands.iter().enumerate() {
        if b.channels != channels {
            channels = b.channels;
            const NAMES: [&str; 8] = ["L", "R", "C", "SUB", "RL", "RR", "SL", "SR"];
            let list: Vec<&str> = (0..8).filter(|c| channels & (1 << c) != 0).map(|c| NAMES[c]).collect();
            let _ = writeln!(out, "Channel: {}", if channels == ALL_CHANNELS { "all".into() } else { list.join(" ") });
        }
        let code = match b.kind {
            FilterKind::Peak => "PK",
            FilterKind::LowShelf => "LSC",
            FilterKind::HighShelf => "HSC",
            FilterKind::LowPass => "LPQ",
            FilterKind::HighPass => "HPQ",
            FilterKind::BandPass => "BP",
            FilterKind::Notch => "NO",
            FilterKind::AllPass => "AP",
        };
        let _ = write!(out, "Filter {}: {} {code} Fc {:.1} Hz", i + 1, if b.enabled { "ON" } else { "OFF" }, b.freq);
        if b.kind.uses_gain() {
            let _ = write!(out, " Gain {:.2} dB", b.gain_db);
        }
        let _ = writeln!(out, " Q {:.3}", b.q);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_european_file() {
        let t = "Equaliser: Generic\nFilter  1: ON  PK       Fc    50,0 Hz  Gain -10,0 dB  Q  2,50\n\
                 Filter  2: ON  LP       Fc   8.000 Hz\nFilter  3: OFF None\n";
        let i = import("x", t);
        assert!(i.skipped.is_empty());
        assert_eq!(i.profile.bands.len(), 2);
        assert_eq!((i.profile.bands[0].freq, i.profile.bands[0].gain_db, i.profile.bands[0].q), (50.0, -10.0, 2.5));
        assert_eq!((i.profile.bands[1].kind, i.profile.bands[1].freq), (FilterKind::LowPass, 8000.0));
    }

    #[test]
    fn reads_autoeq_and_channels() {
        let t = "Preamp: -6.2 dB\nChannel: L\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\n\
                 Channel: all\nFilter 2: ON PK Fc 1000 Hz Gain 1 dB BW Oct 1\nInclude: other.txt\n";
        let i = import("x", t);
        assert_eq!(i.profile.preamp_db, -6.2);
        assert_eq!(i.profile.bands[0].channels, 1);
        assert_eq!(i.profile.bands[1].channels, ALL_CHANNELS);
        assert!((i.profile.bands[1].q - 1.414).abs() < 0.01);
        assert_eq!(i.skipped, ["Include: other.txt"]);
    }

    #[test]
    fn export_reads_back() {
        let mut p = Profile { auto_preamp: false, preamp_db: -3.0, ..Default::default() };
        for k in FilterKind::ALL {
            p.add_band(k, 440.0, if k.uses_gain() { 2.5 } else { 0.0 }, 1.25);
        }
        p.bands[2].channels = 0b10;
        p.bands[4].enabled = false;
        let back = import("SimpleEQ", &export(&p)).profile;
        assert_eq!(back, p);
    }

    #[test]
    fn graphic_curve_lands_near_its_points() {
        let t =
            "GraphicEQ: 25 0; 40 0; 63 3; 100 4; 160 3; 250 0; 400 0; 630 0; 1000 0; 1600 0; 2500 0; 4000 0; 6300 0";
        let p = import("x", t).profile;
        assert!((p.response_db(48_000.0, 100.0, 0) - 4.0).abs() < 2.5);
        assert!(p.response_db(48_000.0, 2_500.0, 0).abs() < 0.5);
    }
}
