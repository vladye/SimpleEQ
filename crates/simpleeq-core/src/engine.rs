//! Real-time equalizer. `process` never allocates, locks or blocks.

use crate::biquad::{Coeffs, FilterKind, State};
use crate::bus::{RtBand, RtParams};
use crate::{MAX_BANDS, MAX_CHANNELS};

/// Settings glide in steps of this many frames, which keeps dragging smooth.
const STEP: usize = 32;

#[derive(Clone, Copy)]
struct Live {
    kind: FilterKind,
    channels: u32,
    log_freq: f64,
    gain_db: f64,
    q: f64,
    /// 0 = band is out of the path, 1 = fully in.
    mix: f64,
    mix_from: f64,
    coeffs: Coeffs,
    state: [State; MAX_CHANNELS],
}

pub struct Engine {
    sample_rate: f64,
    channels: usize,
    bands: [Live; MAX_BANDS],
    preamp: f64,
    glide: f64,
    fade: f64,
    started: bool,
}

impl Engine {
    pub fn new(sample_rate: f32, channels: usize) -> Self {
        let sr = sample_rate.clamp(8_000.0, 768_000.0) as f64;
        Self {
            sample_rate: sr,
            channels: channels.max(1),
            bands: [Live {
                kind: FilterKind::Peak,
                channels: u32::MAX,
                log_freq: 1_000f64.ln(),
                gain_db: 0.0,
                q: 0.707,
                mix: 0.0,
                mix_from: 0.0,
                coeffs: Coeffs::IDENTITY,
                state: [State::default(); MAX_CHANNELS],
            }; MAX_BANDS],
            preamp: 1.0,
            glide: 1.0 - (-(STEP as f64) / (sr * 0.012)).exp(),
            fade: STEP as f64 / (sr * 0.010),
            started: false,
        }
    }

    /// Equalizes interleaved audio in place.
    pub fn process(&mut self, buf: &mut [f32], params: &RtParams) {
        let on = params.enabled != 0;
        let preamp_to = if on { sane(params.preamp, 1.0).clamp(0.0, 100.0) } else { 1.0 };
        if !self.started {
            self.preamp = preamp_to;
        }
        let chans = self.channels.min(MAX_CHANNELS);

        for chunk in buf.chunks_mut(STEP * self.channels) {
            let from = self.preamp;
            self.preamp += (preamp_to - from) * self.glide;
            let step = (self.preamp - from) / (chunk.len() / self.channels).max(1) as f64;
            for (i, frame) in chunk.chunks_exact_mut(self.channels).enumerate() {
                let g = (from + step * i as f64) as f32;
                frame.iter_mut().for_each(|s| *s = if s.is_finite() { *s * g } else { 0.0 });
            }

            for (live, target) in self.bands.iter_mut().zip(&params.bands) {
                if !live.advance(target, on, self.sample_rate, self.glide, self.fade, !self.started) {
                    continue;
                }
                let frames = (chunk.len() / self.channels).max(1) as f64;
                let mix_step = (live.mix - live.mix_from) / frames;
                for ch in 0..chans {
                    if live.channels & (1 << ch) == 0 {
                        continue;
                    }
                    let state = &mut live.state[ch];
                    let mut mix = live.mix_from;
                    for s in chunk[ch..].iter_mut().step_by(self.channels) {
                        mix += mix_step;
                        let x = *s as f64;
                        let y = state.tick(&live.coeffs, x);
                        *s = (x + (y - x) * mix) as f32;
                    }
                    state.sanitize();
                }
            }
            self.started = true;
        }
    }
}

fn sane(v: f32, fallback: f64) -> f64 {
    if v.is_finite() { v as f64 } else { fallback }
}

impl Live {
    /// Moves one step towards the target. False when the band is idle.
    fn advance(&mut self, t: &RtBand, on: bool, sr: f64, glide: f64, fade: f64, snap: bool) -> bool {
        let want = on && t.enabled != 0;
        self.mix_from = self.mix;
        if !want && self.mix == 0.0 {
            return false;
        }
        let kind = FilterKind::from_u32(t.kind).unwrap_or(FilterKind::Peak);
        let fresh = self.mix == 0.0;
        if fresh {
            // Silent right now, so it can jump straight to the new settings.
            self.kind = kind;
            self.channels = t.channels;
            self.state = [State::default(); MAX_CHANNELS];
        }
        // A new type or channel set needs a fade out first, then a fade in.
        let swap = kind != self.kind || t.channels != self.channels;
        let mix_to = if want && !swap { 1.0 } else { 0.0 };
        self.mix = if snap { mix_to } else { self.mix + (mix_to - self.mix).clamp(-fade, fade) };

        if want && !swap {
            let lf = sane(t.freq, 1_000.0).clamp(1.0, sr * 0.49).ln();
            let gain = sane(t.gain_db, 0.0).clamp(-60.0, 60.0);
            let q = sane(t.q, 0.707).clamp(0.05, 100.0);
            let k = if fresh || snap { 1.0 } else { glide };
            let moved = fresh
                || (lf - self.log_freq).abs() > 1e-6
                || (gain - self.gain_db).abs() > 1e-5
                || (q - self.q).abs() > 1e-6;
            if moved {
                self.log_freq += (lf - self.log_freq) * k;
                self.gain_db += (gain - self.gain_db) * k;
                self.q += (q - self.q) * k;
                self.coeffs = Coeffs::design(self.kind, sr, self.log_freq.exp(), self.gain_db, self.q);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Profile;

    fn sine(freq: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let s = (i as f32 * freq * std::f32::consts::TAU / 48_000.0).sin() * 0.1;
                [s, s]
            })
            .collect()
    }

    fn level_db(buf: &[f32], ch: usize) -> f32 {
        let tail: Vec<f32> = buf.iter().skip(ch).step_by(2).skip(buf.len() / 4).copied().collect();
        let rms = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
        20.0 * (rms / (0.1 / 2f32.sqrt())).log10()
    }

    #[test]
    fn measured_gain_matches_the_curve() {
        let mut p = Profile { auto_preamp: false, ..Default::default() };
        p.add_band(FilterKind::Peak, 1_000.0, 6.0, 1.0);
        p.add_band(FilterKind::LowShelf, 200.0, -4.0, 0.7);
        for f in [100.0, 1_000.0, 5_000.0] {
            let mut e = Engine::new(48_000.0, 2);
            let mut buf = sine(f, 48_000);
            let rt = p.to_rt(true);
            buf.chunks_mut(960).for_each(|b| e.process(b, &rt));
            let want = p.response_db(48_000.0, f as f64, 0) as f32;
            assert!((level_db(&buf, 0) - want).abs() < 0.05, "{f} Hz");
        }
    }

    #[test]
    fn channel_mask_is_respected() {
        let mut p = Profile { auto_preamp: false, ..Default::default() };
        p.add_band(FilterKind::Peak, 1_000.0, 6.0, 1.0);
        p.bands[0].channels = 0b10;
        let mut e = Engine::new(48_000.0, 2);
        let mut buf = sine(1_000.0, 48_000);
        e.process(&mut buf, &p.to_rt(true));
        assert!(level_db(&buf, 0).abs() < 0.01);
        assert!((level_db(&buf, 1) - 6.0).abs() < 0.05);
    }

    #[test]
    fn disabled_is_bit_exact() {
        let mut p = Profile::default();
        p.add_band(FilterKind::Peak, 1_000.0, 6.0, 1.0);
        let mut e = Engine::new(48_000.0, 2);
        let input = sine(440.0, 4_800);
        let mut buf = input.clone();
        e.process(&mut buf, &p.to_rt(false));
        assert_eq!(buf, input);
    }

    #[test]
    fn live_changes_do_not_click() {
        let mut p = Profile { auto_preamp: false, ..Default::default() };
        p.add_band(FilterKind::Peak, 1_000.0, 0.0, 1.0);
        let mut e = Engine::new(48_000.0, 2);
        let mut buf = sine(200.0, 48_000);
        for (i, b) in buf.chunks_mut(960).enumerate() {
            match i {
                10 => p.bands[0].gain_db = 12.0,
                20 => p.bands[0].freq = 200.0,
                30 => p.bands[0].kind = FilterKind::HighPass,
                40 => p.bands[0].enabled = false,
                _ => {}
            }
            e.process(b, &p.to_rt(true));
        }
        let left: Vec<f32> = buf.iter().step_by(2).copied().collect();
        // A 200 Hz sine at 0.4 moves by at most 0.0105 per sample.
        let jump = left.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.015, "jump {jump}");
    }
}
