//! Smoothed spectrum of the live sound for the background of the curve.

use simpleeq_core::bus::Slot;
use std::sync::atomic::Ordering::{Acquire, Relaxed};

const SIZE: usize = 8192;
pub const FLOOR_DB: f32 = -90.0;

pub struct Analyzer {
    window: Vec<f32>,
    /// Sine and cosine of every step round the circle, for the transform.
    circle: Vec<(f32, f32)>,
    before: Vec<f32>,
    after: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    last_pos: u64,
    /// Smoothed loudness of both signals in dB.
    pub loudness: [f32; 2],
    /// Levels in dB at the frequencies passed to `update`.
    pub input: Vec<f32>,
    pub output: Vec<f32>,
}

impl Analyzer {
    pub fn new() -> Self {
        let window = (0..SIZE).map(|i| 0.5 - 0.5 * (i as f32 * std::f32::consts::TAU / SIZE as f32).cos()).collect();
        Self {
            window,
            circle: (0..SIZE / 2)
                .map(|k| (-std::f64::consts::TAU * k as f64 / SIZE as f64).sin_cos())
                .map(|(s, c)| (s as f32, c as f32))
                .collect(),
            before: vec![0.0; SIZE],
            after: vec![0.0; SIZE],
            re: vec![0.0; SIZE],
            im: vec![0.0; SIZE],
            last_pos: 0,
            loudness: [FLOOR_DB; 2],
            input: Vec::new(),
            output: Vec::new(),
        }
    }

    /// Reads the newest sound that went into and came out of `slot`. Falls to the floor when there is none.
    /// Returns whether anything is still visible or moving.
    pub fn update(&mut self, slot: Option<&Slot>, freqs: &[f32], dt: f32) -> bool {
        self.input.resize(freqs.len(), FLOOR_DB);
        self.output.resize(freqs.len(), FLOOR_DB);
        let fall = 45.0 * dt;
        // Same speed at any frame rate.
        let rise = 1.0 - (-dt * 28.0).exp();
        let Some(s) = slot.filter(|s| s.scope_pos.load(Acquire) != self.last_pos) else {
            let mut moving = false;
            for v in self.input.iter_mut().chain(&mut self.output) {
                moving |= *v > FLOOR_DB;
                *v = (*v - fall).max(FLOOR_DB);
            }
            return moving;
        };
        self.last_pos = s.scope_pos.load(Acquire);
        s.read_scope(&mut self.before, &mut self.after);
        for (shown, buf) in self.loudness.iter_mut().zip([&self.before, &self.after]) {
            let now = &buf[SIZE - 4096..];
            let power = now.iter().map(|s| s * s).sum::<f32>() / now.len() as f32;
            *shown += (10.0 * power.max(1e-9).log10() - *shown) * (dt * 6.0).min(1.0);
        }
        // Two real signals fit in one complex transform.
        for i in 0..SIZE {
            self.re[i] = self.before[i] * self.window[i];
            self.im[i] = self.after[i] * self.window[i];
        }
        fft(&mut self.re, &mut self.im, &self.circle);

        let half = SIZE / 2;
        let bin = s.sample_rate.load(Relaxed).max(8_000) as f32 / SIZE as f32;
        let power = |k: usize| -> (f32, f32) {
            let m = SIZE - k;
            let (a, b, c, d) = (self.re[k], self.im[k], self.re[m], self.im[m]);
            (((a + c).powi(2) + (b - d).powi(2)) * 0.25, ((b + d).powi(2) + (c - a).powi(2)) * 0.25)
        };
        for (i, &f) in freqs.iter().enumerate() {
            let next = freqs.get(i + 1).copied().unwrap_or(f * 1.02);
            let lo = f / bin;
            let hi = (next / bin).max(lo);
            let (mut p1, mut p2) = (0f32, 0f32);
            if hi - lo < 1.0 {
                // Between two bins: interpolate, otherwise the bass looks like stairs.
                let k = (lo as usize).clamp(1, half - 2);
                let t = (lo - k as f32).clamp(0.0, 1.0);
                let (a, b) = (power(k), power(k + 1));
                p1 = a.0 + (b.0 - a.0) * t;
                p2 = a.1 + (b.1 - a.1) * t;
            } else {
                for k in (lo as usize).max(1)..(hi as usize + 1).min(half) {
                    let v = power(k);
                    p1 = p1.max(v.0);
                    p2 = p2.max(v.1);
                }
            }
            // Music falls about 3 dB per octave; the tilt makes it look level.
            let tilt = 3.0 * (f / 1_000.0).log2();
            let scale = 4.0 / SIZE as f32;
            let level = |p: f32| (10.0 * (p * scale * scale).max(1e-14).log10() + tilt).max(FLOOR_DB);
            for (shown, now) in [(&mut self.input[i], level(p1)), (&mut self.output[i], level(p2))] {
                *shown = if now > *shown { *shown + (now - *shown) * rise } else { (*shown - fall).max(now) };
            }
        }
        true
    }
}

/// In-place radix-2 FFT; the length must be a power of two, `circle` half as long.
fn fft(re: &mut [f32], im: &mut [f32], circle: &[(f32, f32)]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        // Block after block, so memory is read in order.
        let half = len / 2;
        for (re, im) in re.chunks_exact_mut(len).zip(im.chunks_exact_mut(len)) {
            let ((ra, rb), (ia, ib)) = (re.split_at_mut(half), im.split_at_mut(half));
            for k in 0..half {
                let (s, c) = circle[k * (n / len)];
                let (tr, ti) = (rb[k] * c - ib[k] * s, rb[k] * s + ib[k] * c);
                (rb[k], ib[k]) = (ra[k] - tr, ia[k] - ti);
                ra[k] += tr;
                ia[k] += ti;
            }
        }
        len *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simpleeq_core::bus::{Bus, Kind, ModulePort, RtParams};

    #[test]
    #[ignore = "a measurement, not a check"]
    fn analyzer_cost() {
        let bus = Bus::new_boxed();
        let freqs: Vec<f32> = (0..258).map(|i| 20.0 * 1000f32.powf(i as f32 / 257.0)).collect();
        let mut a = Analyzer::new();
        let t = std::time::Instant::now();
        for i in 0..500 {
            bus.slots[0].scope_pos.store(20_000 + i, std::sync::atomic::Ordering::Relaxed);
            let slot: &Slot = &bus.slots[0];
            a.update(Some(slot), &freqs, 0.016);
        }
        println!("COST analyzer {:.0} us", t.elapsed().as_secs_f64() * 1e6 / 500.0);
    }

    #[test]
    fn a_tone_shows_up_at_its_frequency_and_level() {
        let bus = Bus::new_boxed();
        bus.beat(0);
        bus.write_params(Kind::Output, &RtParams { enabled: 1, preamp: 0.1, ..Default::default() });
        let mut m = ModulePort::new(Kind::Output, 1, 48_000.0, 2, 480);
        m.attach(&bus, 48_000, "x", 0);
        for b in 0..40 {
            let mut buf: Vec<f32> = (0..480)
                .flat_map(|i| [((b * 480 + i) as f32 * 1_000.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5; 2])
                .collect();
            m.process(Some(&bus), &mut buf, 0, &mut |_, _| {});
        }
        let freqs: Vec<f32> = (0..200).map(|i| 20.0 * 1000f32.powf(i as f32 / 199.0)).collect();
        let mut a = Analyzer::new();
        for _ in 0..30 {
            a.last_pos = 0;
            let slot: &Slot = &bus.slots[0];
            a.update(Some(slot), &freqs, 0.016);
        }
        let top = |v: &[f32]| v.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        let (i, level) = top(&a.input);
        assert!((freqs[i] / 1_000.0).log2().abs() < 0.08, "peak at {}", freqs[i]);
        assert!((level + 6.0).abs() < 1.5, "level {level}");
        assert!((top(&a.output).1 + 26.0).abs() < 1.5);
    }
}
