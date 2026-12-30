//! Safety limiter without any delay: output never exceeds the ceiling, so
//! boosting cannot clip. All channels share one gain, which keeps the stereo image.
//!
//! The gain drops at the very sample that would be too loud. That does not
//! click, because the needed gain is exactly 1 where a wave crosses the ceiling
//! and falls smoothly from there.

use crate::MAX_CHANNELS;

pub struct Limiter {
    /// Samples per frame in the buffer; only the first `channels` are touched.
    stride: usize,
    channels: usize,
    ceiling: f32,
    release: f32,
    hold_frames: u32,
    hold: u32,
    gain: f32,
    /// Lowest gain applied since the last `take_reduction_db`.
    lowest: f32,
}

impl Limiter {
    pub fn new(sample_rate: f32, channels: usize) -> Self {
        let stride = channels.max(1);
        Self {
            stride,
            channels: stride.min(MAX_CHANNELS),
            ceiling: 0.989, // -0.1 dBFS
            release: 1.0 - (-1.0 / (sample_rate * 0.08)).exp(),
            // Long enough to bridge the gap between two peaks of a bass note.
            hold_frames: (sample_rate * 0.012) as u32,
            hold: 0,
            gain: 1.0,
            lowest: 1.0,
        }
    }

    /// Gain reduction since the last call, in dB (0 or negative).
    pub fn take_reduction_db(&mut self) -> f32 {
        20.0 * std::mem::replace(&mut self.lowest, 1.0).max(1e-6).log10()
    }

    /// Switching `active` off lets the gain glide back, so it never clicks.
    pub fn process(&mut self, buf: &mut [f32], active: bool) {
        for frame in buf.chunks_exact_mut(self.stride) {
            let frame = &mut frame[..self.channels];
            let mut peak = 0f32;
            for s in frame.iter_mut() {
                if !s.is_finite() {
                    *s = 0.0;
                }
                peak = peak.max(s.abs());
            }
            let need = if active && peak > self.ceiling { self.ceiling / peak } else { 1.0 };
            if need < self.gain {
                self.gain = need;
                self.hold = self.hold_frames;
            } else if self.hold > 0 {
                self.hold -= 1;
            } else if self.gain < 1.0 {
                self.gain = (self.gain + (1.0 - self.gain) * self.release).min(need);
                if self.gain > 0.9999 {
                    self.gain = need;
                }
            }
            if self.gain < 1.0 {
                self.lowest = self.lowest.min(self.gain);
                frame.iter_mut().for_each(|s| *s *= self.gain);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_exceeds_ceiling() {
        let mut l = Limiter::new(48_000.0, 2);
        let mut seed = 1u32;
        for block in 0..200 {
            let mut buf: Vec<f32> = (0..960)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    (seed as f32 / u32::MAX as f32 - 0.5) * if block % 7 == 0 { 20.0 } else { 1.0 }
                })
                .collect();
            l.process(&mut buf, true);
            assert!(buf.iter().all(|s| s.abs() <= 0.9895));
        }
        assert!(l.take_reduction_db() < -6.0);
    }

    #[test]
    fn quiet_signal_is_untouched_and_not_delayed() {
        let mut l = Limiter::new(48_000.0, 1);
        let input: Vec<f32> = (0..2000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let mut buf = input.clone();
        l.process(&mut buf, true);
        assert_eq!(buf, input);
    }

    #[test]
    fn a_loud_bass_note_stays_smooth() {
        // 50 Hz at twice full scale: the gain has to settle, not pump or click.
        let mut l = Limiter::new(48_000.0, 1);
        let mut buf: Vec<f32> =
            (0..48_000).map(|i| (i as f32 * 50.0 * std::f32::consts::TAU / 48_000.0).sin() * 2.0).collect();
        l.process(&mut buf, true);
        let jump = buf.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.0135, "jump {jump}"); // the input itself moves by up to 0.0131
        let late = &buf[24_000..];
        assert!(late.iter().fold(0f32, |m, s| m.max(s.abs())) > 0.95);
    }

    #[test]
    fn nan_does_not_poison_the_output() {
        let mut l = Limiter::new(48_000.0, 1);
        let mut buf = vec![0.1; 500];
        buf[10] = f32::NAN;
        buf[11] = f32::INFINITY;
        l.process(&mut buf, true);
        assert!(buf.iter().all(|s| s.is_finite()));
    }
}
