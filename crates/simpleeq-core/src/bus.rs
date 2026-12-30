//! Shared memory between the audio module and the app.
//!
//! The module (inside the Windows audio service) does the EQ itself. Plugins run
//! in the app, so a crashing plugin can never take the system sound down:
//!
//! ```text
//! module: input -> preamp + EQ -> ring "dry" ----(app: plugins)----> ring "wet"
//!         output <- limiter <- wet if it is ready in time, otherwise dry
//! ```
//!
//! Both rings use the same frame numbers. Normally the module waits a moment for
//! the app, so plugins add no delay at all. With `buffered` set it reads one block
//! behind instead, which gives slow plugins a whole block of time.
//!
//! The memory is writable by the user's processes while the module runs as a
//! service, so the module must treat every value in here as untrusted.

use crate::engine::Engine;
use crate::limiter::Limiter;
use crate::{MAX_BANDS, MAX_CHANNELS};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*, fence};

pub const MAGIC: u32 = 0x5145_5053; // "SPEQ"
pub const VERSION: u32 = 1;
/// Name of the shared memory. The module creates it, the app only opens it.
pub const BUS_NAME: &str = "Global\\SimpleEQ.Bus.v1";
/// Auto-reset event per slot, `{prefix}{slot index}`: "new audio is waiting".
pub const EVENT_PREFIX: &str = "Global\\SimpleEQ.Audio.v1.";
/// The answer, also per slot: "the plugins are done with it".
pub const DONE_PREFIX: &str = "Global\\SimpleEQ.Done.v1.";
pub const SLOTS: usize = 8;
pub const RING_FRAMES: usize = 16_384;
/// Longest block the module hands over in one go.
pub const MAX_BLOCK: usize = RING_FRAMES / 4;
pub const SCOPE_FRAMES: usize = 16_384;
/// A slot whose owner has been silent this long may be taken over.
const STALE_MS: i32 = 5_000;

/// What a stream carries. Each kind has its own settings and plugins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    /// Sound on its way to speakers or headphones.
    Output = 0,
    /// A microphone or another input.
    Input = 1,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Output, Kind::Input];

    pub fn i(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct RtBand {
    pub enabled: u32,
    pub kind: u32,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
    pub channels: u32,
}

/// Settings as the audio thread sees them. Only 32-bit fields.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct RtParams {
    pub enabled: u32,
    /// Linear gain.
    pub preamp: f32,
    pub limiter: u32,
    /// The app has at least one plugin running.
    pub plugins: u32,
    /// Give plugins one block of extra time, at the price of that much delay.
    pub buffered: u32,
    pub bands: [RtBand; MAX_BANDS],
}

const PARAM_WORDS: usize = size_of::<RtParams>() / 4;

impl Default for RtParams {
    fn default() -> Self {
        Self { enabled: 0, preamp: 1.0, limiter: 0, plugins: 0, buffered: 0, bands: [RtBand::default(); MAX_BANDS] }
    }
}

impl RtParams {
    fn to_words(self) -> [u32; PARAM_WORDS] {
        // SAFETY: repr(C), only u32/f32 fields, so no padding and any bits are valid.
        unsafe { std::mem::transmute(self) }
    }
    fn from_words(w: [u32; PARAM_WORDS]) -> Self {
        // SAFETY: as above.
        unsafe { std::mem::transmute(w) }
    }
}

/// All-zero memory is a valid, empty bus.
#[repr(C)]
pub struct Bus {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    params_seq: [AtomicU32; 2],
    /// Millisecond clock of the app's last sign of life, 0 before the first.
    heartbeat: AtomicU32,
    _pad: AtomicU32,
    params: [[AtomicU32; PARAM_WORDS]; 2],
    pub slots: [Slot; SLOTS],
}

/// One audio stream (normally one per output device).
#[repr(C)]
pub struct Slot {
    owner: AtomicU32,
    last_tick: AtomicU32,
    epoch: AtomicU32,
    pub sample_rate: AtomicU32,
    pub channels: AtomicU32,
    /// Frames of delay the plugin path adds right now.
    pub latency: AtomicU32,
    /// Blocks for which the app was too late.
    pub missed: AtomicU32,
    /// Limiter gain reduction in dB, as f32 bits.
    pub reduction: AtomicU32,
    /// Peak of the last block before and after processing, f32 bits, left/right.
    pub peak_in: [AtomicU32; 2],
    pub peak_out: [AtomicU32; 2],
    kind: AtomicU32,
    /// Share of real time the module itself needs, f32 bits.
    cost: AtomicU32,
    /// Device name, UTF-16, zero terminated.
    name: [AtomicU32; 64],
    dry_pos: AtomicU64,
    wet_pos: AtomicU64,
    pub scope_pos: AtomicU64,
    scope_in: [AtomicU32; SCOPE_FRAMES],
    scope_out: [AtomicU32; SCOPE_FRAMES],
    dry: [AtomicU32; RING_FRAMES * MAX_CHANNELS],
    wet: [AtomicU32; RING_FRAMES * MAX_CHANNELS],
}

/// Positions carry the stream's epoch, so a late write from an old stream is ignored.
fn tag(epoch: u32, pos: u64) -> u64 {
    (epoch as u64 & 0xFFFF) << 48 | pos & 0xFFFF_FFFF_FFFF
}
fn untag(epoch: u32, v: u64) -> Option<u64> {
    (v >> 48 == epoch as u64 & 0xFFFF).then_some(v & 0xFFFF_FFFF_FFFF)
}
fn getf(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Relaxed))
}
fn setf(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Relaxed)
}

impl Bus {
    /// Heap copy for tests and the demo mode.
    pub fn new_boxed() -> Box<Bus> {
        // SAFETY: all fields are atomics, for which zero is valid.
        let bus: Box<Bus> = unsafe { Box::<Bus>::new_zeroed().assume_init() };
        bus.init();
        bus
    }

    /// Marks fresh zeroed memory as ready. Harmless on a bus in use.
    pub fn init(&self) {
        self.version.store(VERSION, Relaxed);
        self.magic.store(MAGIC, Release);
    }

    pub fn is_valid(&self) -> bool {
        self.magic.load(Acquire) == MAGIC && self.version.load(Relaxed) == VERSION
    }

    /// App side, several times a second. The module processes sound only while this
    /// goes on, so a closed, killed or hung app can never leave SimpleEQ running unseen.
    pub fn beat(&self, now_ms: u32) {
        self.heartbeat.store(now_ms | 1, Release); // never 0
    }

    pub fn is_app_alive(&self, now_ms: u32) -> bool {
        const LIMIT_MS: i32 = 1_500;
        let last = self.heartbeat.load(Acquire);
        last != 0 && (now_ms.wrapping_sub(last) as i32) < LIMIT_MS
    }

    /// App side; one writer at a time.
    pub fn write_params(&self, kind: Kind, p: &RtParams) {
        let seq = &self.params_seq[kind.i()];
        let busy = seq.load(Relaxed) | 1;
        seq.store(busy, Relaxed);
        fence(Release);
        for (a, w) in self.params[kind.i()].iter().zip(p.to_words()) {
            a.store(w, Relaxed);
        }
        let next = busy.wrapping_add(1);
        seq.store(if next == 0 { 2 } else { next }, Release);
    }

    /// Returns new settings when they differ from `seen`. Never blocks.
    pub fn read_params(&self, kind: Kind, seen: &mut u32) -> Option<RtParams> {
        let (seq, params) = (&self.params_seq[kind.i()], &self.params[kind.i()]);
        for _ in 0..4 {
            let a = seq.load(Acquire);
            if a == *seen || a == 0 {
                return None;
            }
            if a & 1 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let words = std::array::from_fn(|i| params[i].load(Relaxed));
            fence(Acquire);
            if seq.load(Relaxed) == a {
                *seen = a;
                return Some(RtParams::from_words(words));
            }
        }
        None
    }
}

impl Slot {
    /// `now_ms` is a wrapping millisecond clock shared by all processes (GetTickCount).
    pub fn is_live(&self, now_ms: u32) -> bool {
        // Signed: another thread may have ticked just after `now_ms` was read.
        let age = now_ms.wrapping_sub(self.last_tick.load(Relaxed)) as i32;
        self.owner.load(Acquire) != 0 && age < STALE_MS
    }

    pub fn kind(&self) -> Kind {
        if self.kind.load(Relaxed) == Kind::Input as u32 { Kind::Input } else { Kind::Output }
    }

    /// Whether sound was processed at or after the moment `begin_ms`.
    pub fn ran_since(&self, begin_ms: u32) -> bool {
        self.owner.load(Acquire) != 0 && self.last_tick.load(Relaxed).wrapping_sub(begin_ms) as i32 >= 0
    }

    pub fn name(&self) -> String {
        let units: Vec<u16> = self.name.iter().map(|a| a.load(Relaxed) as u16).take_while(|u| *u != 0).collect();
        String::from_utf16_lossy(&units)
    }

    pub fn peaks(&self) -> ([f32; 2], [f32; 2]) {
        ([getf(&self.peak_in[0]), getf(&self.peak_in[1])], [getf(&self.peak_out[0]), getf(&self.peak_out[1])])
    }

    /// Processor time the module needs for this stream; 0.01 is one percent of a core.
    pub fn cost(&self) -> f32 {
        getf(&self.cost)
    }

    pub fn reduction_db(&self) -> f32 {
        getf(&self.reduction)
    }

    /// Latest mono samples before and after processing, oldest first.
    pub fn read_scope(&self, before: &mut [f32], after: &mut [f32]) {
        let end = self.scope_pos.load(Acquire);
        for (out, ring) in [(before, &self.scope_in), (after, &self.scope_out)] {
            let n = out.len().min(SCOPE_FRAMES) as u64;
            for (i, s) in out.iter_mut().enumerate() {
                let v = getf(&ring[(end.wrapping_sub(n).wrapping_add(i as u64) % SCOPE_FRAMES as u64) as usize]);
                *s = if v.is_finite() { v } else { 0.0 };
            }
        }
    }
}

/// Full processing path of one stream, module side.
pub struct ModulePort {
    kind: Kind,
    token: u32,
    /// What `attach` was told, to do it again: a stream that pauses for long loses its slot.
    device: Option<([u16; 64], u32)>,
    /// Blocks since the slot was lost.
    lost: u32,
    slot: Option<usize>,
    epoch: u32,
    engine: Engine,
    limiter: Limiter,
    params: RtParams,
    seen: u32,
    channels: usize,
    latency: usize,
    pos: u64,
    route: f32,
    wet: f32,
    ramp: f32,
    sample_rate: f32,
    blocks: u32,
    /// Blocks in a row for which the app was too late.
    strikes: u32,
    cost: f32,
}

/// Wakes the app for a slot. With a condition given, may also wait a little until it holds.
pub type Wake<'a> = &'a mut dyn FnMut(usize, Ready);
/// Says whether the plugins have finished; `None` when nobody needs to wait.
pub type Ready<'a> = Option<&'a dyn Fn() -> bool>;

impl ModulePort {
    /// `token` must be unique per stream and not zero. `max_frames` is the largest
    /// block Windows will ask for.
    pub fn new(kind: Kind, token: u32, sample_rate: f32, channels: usize, max_frames: usize) -> Self {
        Self {
            kind,
            token: token.max(1),
            device: None,
            lost: 0,
            slot: None,
            epoch: 0,
            engine: Engine::new(sample_rate, channels),
            limiter: Limiter::new(sample_rate, channels),
            params: RtParams::default(),
            seen: 0,
            channels: channels.max(1),
            latency: max_frames.clamp(1, MAX_BLOCK),
            pos: 0,
            route: 0.0,
            wet: 0.0,
            ramp: 1.0 / (sample_rate.max(8_000.0) * 0.005),
            sample_rate: sample_rate.max(8_000.0),
            blocks: 0,
            strikes: 0,
            cost: 0.0,
        }
    }

    /// Takes a free or abandoned slot. Without one the EQ still works, plugins do not.
    pub fn attach(&mut self, bus: &Bus, sample_rate: u32, name: &str, now_ms: u32) -> Option<usize> {
        let mut units = [0; 64];
        units.iter_mut().take(63).zip(name.encode_utf16()).for_each(|(a, u)| *a = u);
        self.device = Some((units, sample_rate));
        self.take_slot(bus, now_ms)
    }

    fn take_slot(&mut self, bus: &Bus, now_ms: u32) -> Option<usize> {
        let (name, sample_rate) = self.device?;
        if self.channels > MAX_CHANNELS {
            return None;
        }
        // Free ones first: one that only stands still may belong to paused music.
        let all = || bus.slots.iter().enumerate();
        for (free, (i, slot)) in all().map(|s| (true, s)).chain(all().map(|s| (false, s))) {
            let owner = slot.owner.load(Acquire);
            if (owner == 0) != free || owner != 0 && slot.is_live(now_ms) {
                continue;
            }
            if slot.owner.compare_exchange(owner, self.token, AcqRel, Relaxed).is_err() {
                continue;
            }
            slot.last_tick.store(now_ms, Relaxed);
            self.epoch = slot.epoch.load(Relaxed).wrapping_add(1);
            slot.sample_rate.store(sample_rate, Relaxed);
            slot.channels.store(self.channels as u32, Relaxed);
            slot.latency.store(0, Relaxed);
            slot.kind.store(self.kind as u32, Relaxed);
            slot.missed.store(0, Relaxed);
            slot.name.iter().zip(name).for_each(|(a, u)| a.store(u.into(), Relaxed));
            slot.dry_pos.store(tag(self.epoch, 0), Relaxed);
            slot.wet_pos.store(tag(self.epoch, 0), Relaxed);
            slot.epoch.store(self.epoch, Release);
            self.pos = 0;
            self.slot = Some(i);
            return Some(i);
        }
        None
    }

    pub fn detach(&mut self, bus: &Bus) {
        self.device = None;
        if let Some(i) = self.slot.take() {
            let _ = bus.slots[i].owner.compare_exchange(self.token, 0, AcqRel, Relaxed);
        }
    }

    /// Processes interleaved audio in place. Never allocates, and blocks only as
    /// long as `wake` does.
    pub fn process(&mut self, bus: Option<&Bus>, buf: &mut [f32], now_ms: u32, wake: Wake) {
        // The rings expect blocks of a bounded size.
        for block in buf.chunks_mut(self.latency * self.channels) {
            self.block(bus, block, now_ms, wake);
        }
    }
    fn block(&mut self, bus: Option<&Bus>, buf: &mut [f32], now_ms: u32, wake: Wake) {
        let started = std::time::Instant::now();
        let mut waited = std::time::Duration::ZERO;
        if let Some(p) = bus.and_then(|b| b.read_params(self.kind, &mut self.seen)) {
            self.params = p;
        }
        let held = |me: &Self, b: &Bus| me.slot.is_some_and(|i| b.slots[i].owner.load(Acquire) == me.token);
        if let Some(b) = bus.filter(|b| self.device.is_some() && !held(self, b)) {
            if self.lost.is_multiple_of(50) {
                self.slot = None;
                (self.route, self.wet, self.strikes) = (0.0, 0.0, 0);
                self.take_slot(b, now_ms);
            }
            self.lost = self.lost.wrapping_add(1);
        } else {
            self.lost = 0;
        }
        let slot = match (bus, self.slot) {
            (Some(b), Some(i)) if held(self, b) => Some((i, &b.slots[i])),
            _ => None,
        };
        let ch = self.channels;
        let frames = buf.len() / ch;
        let scope_at = slot.map(|(_, s)| s.scope_pos.load(Relaxed)).unwrap_or(0);
        if let Some((_, s)) = slot {
            s.last_tick.store(now_ms, Relaxed);
            write_scope(&s.scope_in, &s.peak_in, scope_at, buf, ch);
        }

        let alive = bus.is_some_and(|b| b.is_app_alive(now_ms));
        let params = if alive { self.params } else { RtParams::default() };
        self.engine.process(buf, &params);

        if let Some((i, s)) = slot {
            if params.plugins != 0 || self.route > 0.0 {
                let begin = std::time::Instant::now();
                self.exchange(s, buf, frames, &params, &mut |ready| wake(i, ready));
                waited = begin.elapsed();
            } else {
                s.latency.store(0, Relaxed);
                self.strikes = 0;
            }
        } else {
            self.route = 0.0;
        }

        self.limiter.process(buf, params.enabled != 0 && params.limiter != 0);
        if let Some((_, s)) = slot {
            setf(&s.reduction, self.limiter.take_reduction_db());
            write_scope(&s.scope_out, &s.peak_out, scope_at, buf, ch);
            s.scope_pos.store(scope_at.wrapping_add(frames as u64), Release);
            let busy = started.elapsed().saturating_sub(waited).as_secs_f32();
            self.cost += (busy * self.sample_rate / frames.max(1) as f32 - self.cost) * 0.02;
            setf(&s.cost, self.cost);
        }
    }

    fn exchange(&mut self, s: &Slot, buf: &mut [f32], frames: usize, params: &RtParams, wake: &mut dyn FnMut(Ready)) {
        /// After this many late blocks in a row the module stops waiting...
        const PATIENCE: u32 = 3;
        /// ...and only tries again now and then, so a hung app costs nothing.
        const RETRY: u32 = 64;
        let on = params.plugins != 0;
        let ch = self.channels;
        let at = |f: u64| (f % RING_FRAMES as u64) as usize * MAX_CHANNELS;
        for (i, frame) in buf.chunks_exact(ch).enumerate() {
            let base = at(self.pos + i as u64);
            for (c, v) in frame.iter().enumerate() {
                setf(&s.dry[base + c], *v);
            }
        }
        let start = self.pos;
        self.pos += frames as u64;
        s.dry_pos.store(tag(self.epoch, self.pos), Release);

        let lat = if params.buffered != 0 { self.latency as u64 } else { 0 };
        s.latency.store(lat as u32, Relaxed);
        let warm = start >= lat;
        let need = (start + frames as u64).saturating_sub(lat);
        let epoch = self.epoch;
        let finished = || untag(epoch, s.wet_pos.load(Acquire)).unwrap_or(0) >= need;
        self.blocks = self.blocks.wrapping_add(1);
        let wait = lat == 0 && (self.strikes < PATIENCE || self.blocks.is_multiple_of(RETRY));
        wake(if wait { Some(&finished) } else { None });
        let ready = warm && finished();
        self.strikes = if ready { 0 } else { self.strikes.saturating_add(1) };
        if !ready {
            if warm && self.wet > 0.0 {
                s.missed.fetch_add(1, Relaxed);
            }
            self.wet = 0.0;
        }
        for (i, frame) in buf.chunks_exact_mut(ch).enumerate() {
            let step = |v: f32, up: bool| if up { (v + self.ramp).min(1.0) } else { (v - self.ramp).max(0.0) };
            self.route = step(self.route, on && warm);
            self.wet = step(self.wet, ready);
            if self.route == 0.0 {
                continue;
            }
            let base = at((start + i as u64).wrapping_sub(lat));
            for (c, v) in frame.iter_mut().enumerate() {
                let dry = getf(&s.dry[base + c]);
                let mut late = dry;
                if self.wet > 0.0 {
                    let wet = getf(&s.wet[base + c]);
                    late += (if wet.is_finite() { wet } else { 0.0 } - dry) * self.wet;
                }
                *v += (late - *v) * self.route;
            }
        }
    }
}

fn write_scope(ring: &[AtomicU32; SCOPE_FRAMES], peaks: &[AtomicU32; 2], pos: u64, buf: &[f32], ch: usize) {
    let mut peak = [0f32; 2];
    for (i, f) in buf.chunks_exact(ch).enumerate() {
        let (l, r) = (f[0], f[1.min(ch - 1)]);
        peak = [peak[0].max(l.abs()), peak[1].max(r.abs())];
        setf(&ring[(pos.wrapping_add(i as u64) % SCOPE_FRAMES as u64) as usize], (l + r) * 0.5);
    }
    setf(&peaks[0], peak[0]);
    setf(&peaks[1], peak[1]);
}

/// App side of one slot: hands waiting audio to the plugins.
#[derive(Default)]
pub struct AppPort {
    epoch: u32,
    pos: u64,
    buf: Vec<f32>,
}

impl AppPort {
    pub fn new() -> Self {
        Self { epoch: 0, pos: 0, buf: vec![0.0; MAX_BLOCK * MAX_CHANNELS] }
    }

    /// Runs `f(interleaved audio, channels, sample rate)` on everything that is
    /// waiting, at most `MAX_BLOCK` frames at a time. Returns processed frames.
    pub fn pump(&mut self, slot: &Slot, mut f: impl FnMut(&mut [f32], usize, u32)) -> usize {
        self.buf.resize(MAX_BLOCK * MAX_CHANNELS, 0.0);
        let epoch = slot.epoch.load(Acquire);
        let Some(end) = untag(epoch, slot.dry_pos.load(Acquire)) else { return 0 };
        if epoch != self.epoch {
            self.epoch = epoch;
            self.pos = 0;
        }
        // After a long stall old audio is useless: skip to the newest block.
        if end.saturating_sub(self.pos) > (RING_FRAMES / 2) as u64 {
            self.pos = end - MAX_BLOCK as u64;
        }
        let ch = (slot.channels.load(Relaxed) as usize).clamp(1, MAX_CHANNELS);
        let sr = slot.sample_rate.load(Relaxed);
        let mut total = 0;
        while self.pos < end {
            let n = ((end - self.pos) as usize).min(MAX_BLOCK);
            let at = |i: usize| ((self.pos + i as u64) % RING_FRAMES as u64) as usize * MAX_CHANNELS;
            for i in 0..n {
                for c in 0..ch {
                    self.buf[i * ch + c] = getf(&slot.dry[at(i) + c]);
                }
            }
            f(&mut self.buf[..n * ch], ch, sr);
            for i in 0..n {
                for c in 0..ch {
                    setf(&slot.wet[at(i) + c], self.buf[i * ch + c]);
                }
            }
            self.pos += n as u64;
            slot.wet_pos.store(tag(epoch, self.pos), Release);
            total += n;
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(plugins: u32) -> RtParams {
        RtParams { enabled: 1, plugins, buffered: 1, ..Default::default() }
    }

    /// A bus whose app is alive at time 0.
    fn live_bus() -> Box<Bus> {
        let bus = Bus::new_boxed();
        bus.beat(0);
        bus
    }

    fn no_wait(_: usize, ready: Ready) {
        assert!(ready.is_none(), "buffered mode never waits");
    }

    fn ramp_block(start: usize) -> Vec<f32> {
        (0..480).flat_map(|i| [((start + i) as f32 * 0.01).sin() * 0.25; 2]).collect()
    }

    #[test]
    fn plugin_audio_comes_back_one_block_later() {
        let bus = live_bus();
        bus.write_params(Kind::Output, &params(1));
        let mut m = ModulePort::new(Kind::Output, 5, 48_000.0, 2, 480);
        assert_eq!(m.attach(&bus, 48_000, "Колонки", 0), Some(0));
        assert_eq!(bus.slots[0].name(), "Колонки");
        let mut app = AppPort::new();
        let mut out = Vec::new();
        for b in 0..40 {
            let mut buf = ramp_block(b * 480);
            m.process(Some(&bus), &mut buf, 0, &mut no_wait);
            app.pump(&bus.slots[0], |a, ch, sr| {
                assert_eq!((ch, sr), (2, 48_000));
                a.iter_mut().for_each(|s| *s *= -2.0);
            });
            out.extend(buf);
        }
        let delay = 480;
        for i in 5_000..19_000 {
            let want = ((i - delay) as f32 * 0.01).sin() * -0.5;
            assert!((out[i * 2] - want).abs() < 1e-4, "frame {i}");
        }
        assert_eq!(bus.slots[0].missed.load(Relaxed), 0);
    }

    #[test]
    fn music_and_microphone_have_their_own_settings() {
        let bus = live_bus();
        bus.write_params(Kind::Output, &RtParams { enabled: 1, preamp: 0.5, ..Default::default() });
        bus.write_params(Kind::Input, &RtParams { enabled: 1, preamp: 2.0, ..Default::default() });
        for (i, (kind, gain)) in [(Kind::Output, 0.5), (Kind::Input, 2.0)].into_iter().enumerate() {
            let mut m = ModulePort::new(kind, 1 + i as u32, 48_000.0, 1, 480);
            m.attach(&bus, 48_000, "x", 100);
            assert_eq!(bus.slots[i].kind(), kind);
            let mut buf = Vec::new();
            for _ in 0..20 {
                buf = vec![0.1; 480];
                m.process(Some(&bus), &mut buf, 200, &mut no_wait);
            }
            assert!((buf[479] - 0.1 * gain).abs() < 1e-4);
            assert!(bus.slots[i].ran_since(150) && !bus.slots[i].ran_since(250));
        }
    }

    #[test]
    fn a_dead_app_never_silences_the_sound() {
        let bus = live_bus();
        bus.write_params(Kind::Output, &params(1));
        let mut m = ModulePort::new(Kind::Output, 5, 48_000.0, 2, 480);
        m.attach(&bus, 48_000, "x", 0);
        let mut app = AppPort::new();
        let mut last = Vec::new();
        for b in 0..60 {
            last = ramp_block(b * 480);
            m.process(Some(&bus), &mut last, 0, &mut no_wait);
            if b < 30 {
                app.pump(&bus.slots[0], |a, _, _| a.fill(0.0));
            }
        }
        assert!(last.iter().any(|s| s.abs() > 0.05), "dry audio must keep playing");
        assert_eq!(bus.slots[0].missed.load(Relaxed), 1);
    }

    #[test]
    fn plugins_normally_add_no_delay() {
        let bus = live_bus();
        bus.write_params(Kind::Output, &RtParams { enabled: 1, plugins: 1, ..Default::default() });
        let mut m = ModulePort::new(Kind::Output, 5, 48_000.0, 2, 480);
        m.attach(&bus, 48_000, "x", 0);
        let mut app = AppPort::new();
        for b in 0..40 {
            let mut buf = ramp_block(b * 480);
            m.process(Some(&bus), &mut buf, 0, &mut |i, ready| {
                app.pump(&bus.slots[i], |a, _, _| a.iter_mut().for_each(|s| *s *= -2.0));
                assert!(ready.expect("may wait")());
            });
            let want = ramp_block(b * 480);
            if b > 1 {
                assert!(buf.iter().zip(&want).all(|(a, w)| (a + 2.0 * w).abs() < 1e-5), "block {b}");
            }
        }
        assert_eq!((bus.slots[0].latency.load(Relaxed), bus.slots[0].missed.load(Relaxed)), (0, 0));
        assert!(bus.slots[0].cost() > 0.0);
    }

    #[test]
    fn a_hung_app_is_not_waited_for_all_the_time() {
        let bus = live_bus();
        bus.write_params(Kind::Output, &RtParams { enabled: 1, plugins: 1, ..Default::default() });
        let mut m = ModulePort::new(Kind::Output, 5, 48_000.0, 2, 480);
        m.attach(&bus, 48_000, "x", 0);
        let mut waits = 0;
        for b in 0..640 {
            let mut buf = ramp_block(b * 480);
            m.process(Some(&bus), &mut buf, 0, &mut |_, ready| waits += ready.is_some() as u32);
            assert_eq!(buf, ramp_block(b * 480), "sound goes on unchanged");
        }
        assert!(waits <= 14, "{waits} waits");
    }

    #[test]
    fn a_closed_app_means_untouched_sound() {
        let bus = Bus::new_boxed();
        bus.write_params(Kind::Output, &RtParams { enabled: 1, preamp: 0.25, limiter: 1, ..Default::default() });
        let mut m = ModulePort::new(Kind::Output, 5, 48_000.0, 2, 480);
        m.attach(&bus, 48_000, "x", 0);
        let mut last_equals_input = |now: u32, blocks: usize| {
            let mut same = false;
            for b in 0..blocks {
                let mut buf = ramp_block(b * 480);
                m.process(Some(&bus), &mut buf, now, &mut no_wait);
                same = buf.iter().zip(ramp_block(b * 480)).all(|(a, w)| (a - w).abs() < 1e-5);
            }
            same
        };
        assert!(last_equals_input(1_000, 30), "never started");
        bus.beat(1_000);
        assert!(!last_equals_input(1_200, 30), "running");
        assert!(last_equals_input(4_000, 60), "gone without saying goodbye");
        bus.beat(4_000);
        assert!(!last_equals_input(4_100, 30), "back again");
    }

    #[test]
    fn slots_are_shared_out_and_recovered() {
        let bus = live_bus();
        let mk = |t| ModulePort::new(Kind::Output, t, 48_000.0, 2, 480);
        let mut ports: Vec<_> = (1..=9).map(mk).collect();
        let got: Vec<_> = ports.iter_mut().map(|p| p.attach(&bus, 48_000, "x", 0)).collect();
        assert_eq!(got[7], Some(7));
        assert_eq!(got[8], None);
        ports[3].detach(&bus);
        assert_eq!(ports[8].attach(&bus, 48_000, "x", 0), Some(3));
        assert_eq!(mk(77).attach(&bus, 48_000, "x", STALE_MS as u32 + 1), Some(0));
    }

    #[test]
    fn hostile_memory_does_not_break_the_module() {
        let bus = live_bus();
        let mut bad = params(1);
        bad.preamp = f32::NAN;
        bad.bands.fill(RtBand { enabled: 1, kind: 999, freq: f32::NAN, gain_db: f32::INFINITY, q: -1.0, channels: 3 });
        bus.write_params(Kind::Output, &bad);
        let mut m = ModulePort::new(Kind::Output, 5, 48_000.0, 2, 480);
        m.attach(&bus, 48_000, "x", 0);
        for b in 0..50 {
            bus.slots[0].wet_pos.store(u64::MAX, Relaxed);
            bus.slots[0].wet.iter().for_each(|a| a.store(f32::NAN.to_bits(), Relaxed));
            bus.slots[0].dry_pos.store(u64::MAX, Relaxed);
            let mut buf = ramp_block(b * 480);
            m.process(Some(&bus), &mut buf, 0, &mut no_wait);
            assert!(buf.iter().all(|s| s.is_finite() && s.abs() <= 1000.0));
        }
    }

    #[test]
    fn params_are_never_torn() {
        let bus = live_bus();
        std::thread::scope(|s| {
            s.spawn(|| {
                for i in 1..20_000u32 {
                    let mut p = params(i);
                    p.bands.iter_mut().for_each(|b| b.channels = i);
                    bus.write_params(Kind::Output, &p);
                }
            });
            let mut seen = 0;
            while seen < 39_998 {
                if let Some(p) = bus.read_params(Kind::Output, &mut seen) {
                    assert!(p.bands.iter().all(|b| b.channels == p.plugins));
                }
            }
        });
    }

    #[test]
    fn paused_music_comes_back() {
        let bus = Bus::new_boxed();
        let mk = |t| ModulePort::new(Kind::Output, t, 48_000.0, 2, 480);
        let play = |p: &mut ModulePort, now| p.process(Some(&bus), &mut [0.1; 960], now, &mut |_, _| {});
        let name = |i: usize| bus.slots[i].name();
        let mut music = mk(100);
        assert_eq!(music.attach(&bus, 48_000, "Music", 0), Some(0));
        play(&mut music, 0);
        // It pauses, and others come: they leave its slot alone as long as there are free ones.
        let later = STALE_MS as u32 * 3;
        let mut others: Vec<_> = (0..8).map(|t| mk(200 + t)).collect();
        for (i, p) in others.iter_mut().enumerate() {
            assert_eq!(p.attach(&bus, 48_000, "Other", later), Some((i + 1) % 8));
            play(p, later);
        }
        assert_eq!(name(0), "Other");
        // It goes on while everything is taken, and gets a slot as soon as there is one.
        play(&mut music, later);
        assert!((0..8).all(|i| name(i) == "Other"));
        others[3].detach(&bus);
        for _ in 0..60 {
            play(&mut music, later + 10);
        }
        assert_eq!((name(4), bus.slots[4].is_live(later + 10)), ("Music".into(), true));
        assert!(bus.slots[4].scope_pos.load(Relaxed) > 0, "the graph sees it again");
        // A stream that has ended does not come back.
        music.detach(&bus);
        play(&mut music, later + 20);
        assert_eq!(bus.slots[4].owner.load(Relaxed), 0);
    }
}
