//! Second-order filters (formulas from the public Audio EQ Cookbook).

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u32)]
pub enum FilterKind {
    Peak = 0,
    LowShelf = 1,
    HighShelf = 2,
    LowPass = 3,
    HighPass = 4,
    BandPass = 5,
    Notch = 6,
    AllPass = 7,
}

impl FilterKind {
    pub const ALL: [FilterKind; 8] = [
        FilterKind::Peak,
        FilterKind::LowShelf,
        FilterKind::HighShelf,
        FilterKind::LowPass,
        FilterKind::HighPass,
        FilterKind::BandPass,
        FilterKind::Notch,
        FilterKind::AllPass,
    ];

    pub fn from_u32(v: u32) -> Option<Self> {
        Self::ALL.get(v as usize).copied()
    }

    /// Whether the gain setting does anything for this filter.
    pub fn uses_gain(self) -> bool {
        matches!(self, Self::Peak | Self::LowShelf | Self::HighShelf)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coeffs {
    pub const IDENTITY: Coeffs = Coeffs { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    /// Out-of-range or non-finite input is clamped, so the filter is always stable.
    pub fn design(kind: FilterKind, sample_rate: f64, freq: f64, gain_db: f64, q: f64) -> Self {
        let finite = |v: f64, fallback: f64| if v.is_finite() { v } else { fallback };
        let sr = finite(sample_rate, 48_000.0).clamp(8_000.0, 768_000.0);
        let freq = finite(freq, 1_000.0).clamp(1.0, sr * 0.49);
        let gain_db = finite(gain_db, 0.0).clamp(-60.0, 60.0);
        let q = finite(q, 0.707).clamp(0.05, 100.0);

        let w0 = 2.0 * PI * freq / sr;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a = 10f64.powf(gain_db / 40.0);

        let (b0, b1, b2, a0, a1, a2) = match kind {
            FilterKind::Peak => {
                (1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a)
            }
            FilterKind::LowShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + k),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - k),
                    (a + 1.0) + (a - 1.0) * cos + k,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - k,
                )
            }
            FilterKind::HighShelf => {
                let k = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + k),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - k),
                    (a + 1.0) - (a - 1.0) * cos + k,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - k,
                )
            }
            FilterKind::LowPass => {
                let b = (1.0 - cos) / 2.0;
                (b, 1.0 - cos, b, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            FilterKind::HighPass => {
                let b = (1.0 + cos) / 2.0;
                (b, -(1.0 + cos), b, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            FilterKind::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            FilterKind::Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
            FilterKind::AllPass => (1.0 - alpha, -2.0 * cos, 1.0 + alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
        };
        Coeffs { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
    }

    /// Level change at `freq`, in dB.
    pub fn response_db(&self, sample_rate: f64, freq: f64) -> f64 {
        let w = 2.0 * PI * freq / sample_rate;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = self.b1 * s1 + self.b2 * s2;
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = self.a1 * s1 + self.a2 * s2;
        10.0 * ((nr * nr + ni * ni).max(1e-24) / (dr * dr + di * di).max(1e-24)).log10()
    }
}

/// Filter memory for one channel (transposed direct form II).
#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    z1: f64,
    z2: f64,
}

impl State {
    #[inline(always)]
    pub fn tick(&mut self, c: &Coeffs, x: f64) -> f64 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }

    /// Drops denormals (they are very slow) and recovers from NaN input.
    pub fn sanitize(&mut self) {
        for z in [&mut self.z1, &mut self.z2] {
            if !z.is_finite() || z.abs() < 1e-25 {
                *z = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_hits_its_gain_and_leaves_the_rest() {
        let c = Coeffs::design(FilterKind::Peak, 48_000.0, 1_000.0, 6.0, 1.0);
        assert!((c.response_db(48_000.0, 1_000.0) - 6.0).abs() < 1e-6);
        assert!(c.response_db(48_000.0, 20.0).abs() < 0.05);
    }

    #[test]
    fn shelves_and_cuts_have_the_right_sides() {
        let sr = 48_000.0;
        let ls = Coeffs::design(FilterKind::LowShelf, sr, 200.0, -5.0, 0.707);
        assert!((ls.response_db(sr, 5.0) + 5.0).abs() < 0.05);
        assert!(ls.response_db(sr, 10_000.0).abs() < 0.05);
        let hs = Coeffs::design(FilterKind::HighShelf, sr, 4_000.0, 5.0, 0.707);
        assert!((hs.response_db(sr, 23_000.0) - 5.0).abs() < 0.1);
        let lp = Coeffs::design(FilterKind::LowPass, sr, 1_000.0, 0.0, std::f64::consts::FRAC_1_SQRT_2);
        assert!((lp.response_db(sr, 1_000.0) + 3.01).abs() < 0.02);
        assert!(lp.response_db(sr, 10_000.0) < -38.0);
        let notch = Coeffs::design(FilterKind::Notch, sr, 1_000.0, 0.0, 2.0);
        assert!(notch.response_db(sr, 1_000.0) < -100.0);
        let ap = Coeffs::design(FilterKind::AllPass, sr, 1_000.0, 0.0, 2.0);
        assert!(ap.response_db(sr, 700.0).abs() < 1e-6);
    }

    #[test]
    fn garbage_parameters_stay_stable() {
        for kind in FilterKind::ALL {
            for f in [f64::NAN, -5.0, 0.0, 1e9] {
                for q in [f64::INFINITY, 0.0, -1.0, 1e6] {
                    let c = Coeffs::design(kind, 44_100.0, f, 1e9, q);
                    let mut s = State::default();
                    let mut y = 1.0;
                    for _ in 0..50_000 {
                        y = s.tick(&c, 0.0f64.max(if y == 1.0 { 1.0 } else { 0.0 }));
                    }
                    assert!(y.is_finite(), "{kind:?} f={f} q={q}");
                }
            }
        }
    }
}
