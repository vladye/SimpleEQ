//! Connection to the audio module and the threads that run the plugins.

use simpleeq_core::MAX_CHANNELS;
use simpleeq_core::bus::{AppPort, BUS_NAME, Bus, DONE_PREFIX, EVENT_PREFIX, Kind, MAX_BLOCK, SLOTS};
use simpleeq_host::Processor;
use std::ops::Deref;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::*};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, CreateEventW, EVENT_MODIFY_STATE, GetCurrentThread, OpenEventW,
    SYNCHRONIZATION_SYNCHRONIZE, SetEvent, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL, WaitForSingleObject,
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn now_ms() -> u32 {
    // SAFETY: no preconditions.
    unsafe { GetTickCount() }
}

struct Event(HANDLE);
// SAFETY: event handles may be used from any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn private() -> Self {
        // SAFETY: plain unnamed auto-reset event.
        Self(unsafe { CreateEventW(null(), 0, 0, null()) })
    }
    fn open(name: &str) -> Option<Self> {
        let access = SYNCHRONIZATION_SYNCHRONIZE | EVENT_MODIFY_STATE;
        // SAFETY: valid zero terminated name.
        let h = unsafe { OpenEventW(access, 0, wide(name).as_ptr()) };
        (!h.is_null()).then_some(Self(h))
    }
    fn set(&self) {
        // SAFETY: open handle.
        unsafe { SetEvent(self.0) };
    }
    fn wait(&self, ms: u32) {
        // SAFETY: open handle.
        unsafe { WaitForSingleObject(self.0, ms) };
    }
}
impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        unsafe { CloseHandle(self.0) };
    }
}

/// The bus, either shared with the audio service or private to the demo.
pub enum BusRef {
    Mapped { view: MEMORY_MAPPED_VIEW_ADDRESS, mapping: HANDLE },
    Own(Box<Bus>),
}
// SAFETY: `Bus` consists of atomics only; the mapping lives as long as this value.
unsafe impl Send for BusRef {}
unsafe impl Sync for BusRef {}

impl BusRef {
    fn open() -> Option<Self> {
        let name = wide(BUS_NAME);
        let access = FILE_MAP_READ | FILE_MAP_WRITE;
        // SAFETY: valid zero terminated name; mapping fails if the memory is smaller than `Bus`.
        unsafe {
            let mapping = OpenFileMappingW(access, 0, name.as_ptr());
            if mapping.is_null() {
                return None;
            }
            let view = MapViewOfFile(mapping, access, 0, 0, size_of::<Bus>());
            if view.Value.is_null() {
                CloseHandle(mapping);
                return None;
            }
            let bus = BusRef::Mapped { view, mapping };
            bus.is_valid().then_some(bus)
        }
    }
}
impl Deref for BusRef {
    type Target = Bus;
    fn deref(&self) -> &Bus {
        match self {
            // SAFETY: mapped with size_of::<Bus>() bytes, page aligned, alive until drop.
            BusRef::Mapped { view, .. } => unsafe { &*(view.Value as *const Bus) },
            BusRef::Own(b) => b,
        }
    }
}
impl Drop for BusRef {
    fn drop(&mut self) {
        if let BusRef::Mapped { view, mapping } = self {
            // SAFETY: created in `open`, released once.
            unsafe {
                UnmapViewOfFile(*view);
                CloseHandle(*mapping);
            }
        }
    }
}

/// Listens to one kind of sound where it enters and leaves SimpleEQ, to be played to the user.
pub struct Ear {
    bus: SharedBus,
    status: Arc<Status>,
    after: Arc<AtomicBool>,
    rate: f64,
    slot: Option<usize>,
    /// Place in the stream that is played next. It trails behind the newest sound.
    pos: f64,
    /// Smoothed distance from where `pos` should be. Two devices never run equally fast.
    drift: f64,
    mix: f32,
    fade: f32,
    /// What the user asked for, f32 bits, and the gain that glides there. 1 is as loud as the microphone is.
    volume: Arc<AtomicU32>,
    gain: f32,
    sound: [Vec<f32>; 2],
}

impl Ear {
    const WINDOW: usize = 4096;
    /// Room for the blocks in which a device delivers.
    const MARGIN: f64 = 720.0;

    pub fn fill(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let bus = self.bus.lock().unwrap().clone();
        let slot = usize::try_from(self.status.slot.load(Relaxed)).ok().filter(|i| *i < SLOTS);
        let Some((b, i)) = bus.as_ref().zip(slot).filter(|(b, i)| b.slots[*i].is_live(now_ms())) else {
            self.slot = None;
            return;
        };
        let s = &b.slots[i];
        let [before, after] = &mut self.sound;
        let mut end = s.scope_pos.load(Acquire);
        for _ in 0..4 {
            s.read_scope(before, after);
            let now = s.scope_pos.load(Acquire);
            if now == std::mem::replace(&mut end, now) {
                break;
            }
        }
        let step = s.sample_rate.load(Relaxed).max(8_000) as f64 / self.rate;
        let need = out.len() as f64 * step;
        let want = need + Self::MARGIN;
        let gap = end as f64 - self.pos;
        if self.slot != Some(i) || gap < need + 4.0 || gap > want + 1_440.0 {
            (self.slot, self.pos, self.drift, self.fade) = (Some(i), end as f64 - want, 0.0, 0.0);
        } else {
            self.drift += (gap - want - self.drift) * 0.02;
        }
        let step = step * (1.0 + (self.drift / 40_000.0).clamp(-0.004, 0.004));
        let first = end as f64 - Self::WINDOW as f64;
        let ramp = (100.0 / self.rate) as f32; // 10 ms

        // Nothing makes it louder or quieter by itself: one wants to hear how it really is.
        let volume = f32::from_bits(self.volume.load(Relaxed));
        let goal = if self.after.load(Relaxed) { 1.0 } else { 0.0 };
        for v in out {
            let at = self.pos - first;
            if at >= 1.0 && (at as usize) + 2 < Self::WINDOW {
                let (b, a) = (between(before, at), between(after, at));
                *v = soft((b + (a - b) * self.mix) * self.fade * self.gain);
            }
            self.gain += (volume - self.gain) * ramp;
            self.mix += (goal - self.mix).clamp(-ramp, ramp);
            self.fade = (self.fade + ramp).min(1.0);
            self.pos += step;
        }
    }
}

/// Leaves normal levels alone and rounds off what would be too loud.
fn soft(v: f32) -> f32 {
    const KNEE: f32 = 0.7;
    let over = v.abs() - KNEE;
    if over <= 0.0 { v } else { (KNEE + (1.0 - KNEE) * (over / (1.0 - KNEE)).tanh()).copysign(v) }
}

/// Cubic interpolation at a fractional place.
fn between(x: &[f32], at: f64) -> f32 {
    let i = at as usize;
    let t = (at - i as f64) as f32;
    let (a, b, c, d) = (x[i - 1], x[i], x[i + 1], x[i + 2]);
    let (p, q) = (0.5 * (c - a), 0.5 * (d - b));
    let e = b - c;
    ((2.0 * e + p + q) * t + (-3.0 * e - 2.0 * p - q)) * t * t + p * t + b
}

enum Cmd {
    Insert(u64, Processor),
    Remove(u64),
    Order(Vec<(u64, bool)>),
}

/// What a lane thread tells the window.
struct Status {
    /// Slot whose sound goes through the plugins, -1 when there is none.
    slot: AtomicI32,
    /// Share of real time the plugins use, f32 bits.
    load: AtomicU32,
    /// Full name of the device the plugins and the graph stay on, empty for any.
    follow: Mutex<String>,
}

impl Status {
    fn new(slot: i32) -> Arc<Self> {
        Arc::new(Self { slot: AtomicI32::new(slot), load: AtomicU32::new(0), follow: Mutex::default() })
    }
}

type SharedBus = Arc<Mutex<Option<Arc<BusRef>>>>;

pub struct Audio {
    bus: SharedBus,
    quit: Arc<AtomicBool>,
    status: Vec<Arc<Status>>,
    cmds: Vec<Sender<Cmd>>,
    threads: Vec<JoinHandle<()>>,
}

impl Audio {
    /// Music and microphone get a thread each, so a slow plugin on one never
    /// holds up the other.
    pub fn start(demo: bool) -> Self {
        let bus: SharedBus = Arc::default();
        if demo {
            *bus.lock().unwrap() = Some(Arc::new(BusRef::Own(Bus::new_boxed())));
        }
        let mut audio = Self { bus, quit: Arc::default(), status: Vec::new(), cmds: Vec::new(), threads: Vec::new() };
        for kind in Kind::ALL {
            let status = Status::new(-1);
            let (tx, rx) = channel();
            let mut wired = None;
            if let Some(own) = audio.bus() {
                let (event, done) = (Arc::new(Event::private()), Arc::new(Event::private()));
                wired = Some(Wired { slot: None, audio: event.clone(), done: done.clone() });
                let quit = audio.quit.clone();
                audio.threads.push(std::thread::spawn(move || demo_source(kind, &own, &event, &done, &quit)));
            }
            let lane = Lane::new(kind, status.clone(), rx, wired);
            let (bus, quit) = (audio.bus.clone(), audio.quit.clone());
            audio.threads.push(std::thread::spawn(move || lane.run(&bus, &quit)));
            audio.status.push(status);
            audio.cmds.push(tx);
        }
        audio
    }

    pub fn bus(&self) -> Option<Arc<BusRef>> {
        self.bus.lock().unwrap().clone()
    }

    /// Index of the stream of this kind that is running now.
    pub fn slot(&self, kind: Kind) -> Option<usize> {
        usize::try_from(self.status[kind.i()].slot.load(Relaxed)).ok().filter(|i| *i < SLOTS)
    }

    pub fn load(&self, kind: Kind) -> f32 {
        f32::from_bits(self.status[kind.i()].load.load(Relaxed))
    }

    /// `after` chooses between the sound that enters SimpleEQ and the one that leaves it.
    pub fn ear(&self, kind: Kind, after: Arc<AtomicBool>, volume: Arc<AtomicU32>, sample_rate: u32) -> Ear {
        Ear {
            bus: self.bus.clone(),
            status: self.status[kind.i()].clone(),
            mix: if after.load(Relaxed) { 1.0 } else { 0.0 },
            after,
            rate: sample_rate as f64,
            slot: None,
            pos: 0.0,
            drift: 0.0,
            fade: 0.0,
            gain: f32::from_bits(volume.load(Relaxed)),
            volume,
            sound: [vec![0.0; Ear::WINDOW], vec![0.0; Ear::WINDOW]],
        }
    }

    /// Keeps the plugins and the graph on one device, whatever happens on the others.
    pub fn follow(&self, kind: Kind, full_name: String) {
        let mut now = self.status[kind.i()].follow.lock().unwrap();
        if *now != full_name {
            *now = full_name;
        }
    }

    pub fn insert(&self, kind: Kind, id: u64, p: Processor) {
        let _ = self.cmds[kind.i()].send(Cmd::Insert(id, p));
    }
    pub fn remove(&self, kind: Kind, id: u64) {
        let _ = self.cmds[kind.i()].send(Cmd::Remove(id));
    }
    pub fn order(&self, kind: Kind, order: Vec<(u64, bool)>) {
        let _ = self.cmds[kind.i()].send(Cmd::Order(order));
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.quit.store(true, Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

struct Stage {
    id: u64,
    on: bool,
    mix: f32,
    proc: Processor,
}

/// The plugins in order. Switching one on or off fades over 10 ms.
struct Chain {
    stages: Vec<Stage>,
    dry: Vec<f32>,
}

impl Chain {
    fn apply(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Insert(id, proc) => {
                self.stages.retain(|s| s.id != id);
                self.stages.push(Stage { id, on: false, mix: 0.0, proc });
            }
            Cmd::Remove(id) => self.stages.retain(|s| s.id != id),
            Cmd::Order(order) => {
                for s in &mut self.stages {
                    s.on = order.contains(&(s.id, true));
                }
                self.stages.sort_by_key(|s| order.iter().position(|(id, _)| *id == s.id).unwrap_or(usize::MAX));
            }
        }
    }

    fn process(&mut self, buf: &mut [f32], channels: usize, sample_rate: u32) {
        let step = 1.0 / (sample_rate.max(8_000) as f32 * 0.010);
        for s in &mut self.stages {
            if !s.on && s.mix == 0.0 {
                continue;
            }
            let fading = s.mix < 1.0 || !s.on;
            if fading {
                self.dry[..buf.len()].copy_from_slice(buf);
            }
            s.proc.process(buf, channels);
            if fading {
                for (wet, dry) in buf.chunks_mut(channels).zip(self.dry.chunks(channels)) {
                    s.mix = if s.on { (s.mix + step).min(1.0) } else { (s.mix - step).max(0.0) };
                    wet.iter_mut().zip(dry).for_each(|(w, d)| *w = d + (*w - d) * s.mix);
                }
            }
        }
    }
}

/// The two events of one slot.
struct Wired {
    /// `None` in the demo, where the events fit any slot.
    slot: Option<usize>,
    audio: Arc<Event>,
    done: Arc<Event>,
}

struct Lane {
    kind: Kind,
    status: Arc<Status>,
    cmds: Receiver<Cmd>,
    chain: Chain,
    port: AppPort,
    wired: Option<Wired>,
    current: Option<usize>,
    heard: Instant,
    load: f32,
    /// Slots of the device to stay on, looked up now and then.
    allowed: [bool; SLOTS],
    looked: Option<Instant>,
}

impl Lane {
    fn new(kind: Kind, status: Arc<Status>, cmds: Receiver<Cmd>, wired: Option<Wired>) -> Self {
        let chain = Chain { stages: Vec::new(), dry: vec![0.0; MAX_BLOCK * MAX_CHANNELS] };
        let port = AppPort::new();
        Self {
            kind,
            status,
            cmds,
            chain,
            port,
            wired,
            current: None,
            heard: Instant::now(),
            load: 0.0,
            allowed: [true; SLOTS],
            looked: None,
        }
    }

    fn run(mut self, shared: &SharedBus, quit: &AtomicBool) {
        let mut task = 0;
        // SAFETY: valid string and out pointer; the pseudo handle is always valid.
        unsafe {
            if AvSetMmThreadCharacteristicsW(wide("Pro Audio").as_ptr(), &mut task).is_null() {
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            }
        }
        while !quit.load(Relaxed) {
            while let Ok(cmd) = self.cmds.try_recv() {
                self.chain.apply(cmd);
            }
            let bus = {
                let mut guard = shared.lock().unwrap();
                if guard.is_none() {
                    *guard = BusRef::open().map(Arc::new);
                }
                guard.clone()
            };
            let Some(bus) = bus else {
                std::thread::sleep(Duration::from_millis(300));
                continue;
            };
            // As long as this goes on, the module inside Windows does its work.
            bus.beat(now_ms());
            self.choose(&bus);
            self.status.slot.store(self.current.map_or(-1, |c| c as i32), Relaxed);

            // Without plugins there is nothing to hurry for.
            let idle = self.chain.stages.is_empty();
            let patience = if idle { 100 } else { 20 };
            match &self.wired {
                Some(w) => w.audio.wait(patience),
                None => std::thread::sleep(Duration::from_millis(patience.min(50) as u64)),
            }
            self.pump(&bus);
        }
    }

    /// Plugins keep one state, so they follow one stream: the audible one of the chosen device.
    fn choose(&mut self, bus: &Bus) {
        let now = now_ms();
        if self.looked.is_none_or(|t| t.elapsed() > Duration::from_millis(200)) {
            self.looked = Some(Instant::now());
            let wish = self.status.follow.lock().unwrap().clone();
            let fits = |i: usize| wish.is_empty() || simpleeq_setup::same_device(&wish, &bus.slots[i].name());
            self.allowed = std::array::from_fn(fits);
        }
        let live = |i: usize| self.allowed[i] && bus.slots[i].is_live(now) && bus.slots[i].kind() == self.kind;
        let audible = |i: usize| {
            let (p, _) = bus.slots[i].peaks();
            live(i) && p[0].max(p[1]) > 1e-5
        };
        let before = self.current;
        let gone = self.current.is_none_or(|c| !live(c));
        if self.current.is_some_and(audible) {
            self.heard = Instant::now();
        } else if gone || self.heard.elapsed() > Duration::from_secs(1) {
            if let Some(i) = (0..SLOTS).find(|i| audible(*i)) {
                self.current = Some(i);
                self.heard = Instant::now();
            } else if gone {
                self.current = (0..SLOTS).find(|i| live(*i));
            }
        }
        if self.current != before {
            self.port = AppPort::new();
        }
        let demo = self.wired.as_ref().is_some_and(|w| w.slot.is_none());
        if !demo && self.wired.as_ref().and_then(|w| w.slot) != self.current {
            self.wired = self.current.and_then(|i| {
                Some(Wired {
                    slot: Some(i),
                    audio: Arc::new(Event::open(&format!("{EVENT_PREFIX}{i}"))?),
                    done: Arc::new(Event::open(&format!("{DONE_PREFIX}{i}"))?),
                })
            });
        }
    }

    fn pump(&mut self, bus: &Bus) {
        let Some(i) = self.current else { return };
        let started = Instant::now();
        let mut rate = 48_000;
        let chain = &mut self.chain;
        let frames = self.port.pump(&bus.slots[i], |buf, ch, sr| {
            rate = sr;
            chain.process(buf, ch, sr);
        });
        if frames > 0 {
            if let Some(w) = &self.wired {
                w.done.set();
            }
            let available = frames as f32 / rate.max(1) as f32;
            self.load += (started.elapsed().as_secs_f32() / available - self.load) * 0.05;
            self.status.load.store(self.load.to_bits(), Relaxed);
        }
    }
}

/// Made-up music or speech through the real processing path, without touching the speakers.
fn demo_source(kind: Kind, bus: &BusRef, event: &Event, done: &Event, quit: &AtomicBool) {
    use simpleeq_core::bus::ModulePort;
    const RATE: f32 = 48_000.0;
    let mut port = ModulePort::new(kind, 1 + kind as u32, RATE, 2, 480);
    port.attach(bus, RATE as u32, "Demo", now_ms());
    let mut noise = 0x1234_5678u32;
    let mut pink = [0f32; 3];
    let mut phase = [0f32; 8];
    let mut clock = 0u64;
    let start = Instant::now();
    // For measuring what the window costs while nothing plays.
    let quiet = std::env::var_os("SIMPLEEQ_DEMO_QUIET").is_some();
    while !quit.load(Relaxed) {
        let mut buf = [0f32; 960];
        for frame in buf.as_chunks_mut::<2>().0 {
            let time = clock as f32 / RATE;
            clock += 1;
            if quiet {
                continue;
            }
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            let white = noise as f32 / u32::MAX as f32 - 0.5;
            if kind == Kind::Input {
                // Syllables of a buzzing 120 Hz tone, over a fan and mains hum.
                let word = ((time * 2.6).sin().max(0.0) * (time * 0.7).sin().abs()).sqrt();
                phase[0] = (phase[0] + (118.0 + 14.0 * (time * 1.3).sin()) / RATE).fract();
                let voice: f32 = (1..30)
                    .map(|h| {
                        let f = h as f32 * 120.0;
                        let bump = |centre: f32, width: f32| (-((f - centre) / width).powi(2)).exp();
                        (phase[0] * h as f32 * std::f32::consts::TAU).sin()
                            * (bump(500.0, 380.0) + 0.4 * bump(2_400.0, 600.0) + 0.04)
                    })
                    .sum();
                pink[0] = 0.985 * pink[0] + white * 0.05;
                let hum = (time * 50.0 * std::f32::consts::TAU).sin() * 0.006;
                frame.fill(voice * word * 0.12 + white * (0.006 + 0.03 * word) + pink[0] * 0.12 + hum);
                continue;
            }
            pink[0] = 0.997 * pink[0] + white * 0.03;
            pink[1] = 0.96 * pink[1] + white * 0.08;
            pink[2] = 0.6 * pink[2] + white * 0.12;
            let beat = (time * 2.0).fract();
            let root = [55.0, 65.4, 49.0, 73.4][(time * 0.5) as usize % 4];
            let mut s = pink.iter().sum::<f32>() * (0.4 + 0.5 * (-beat * 9.0).exp());
            for (k, ph) in phase.iter_mut().enumerate() {
                let f = root * [1.0, 2.0, 3.0, 4.0, 5.0, 8.0, 12.0, 16.0][k];
                *ph = (*ph + f / RATE).fract();
                s += (*ph * std::f32::consts::TAU).sin() * 0.16 / (k as f32 + 1.0);
            }
            frame[0] = s * 0.55;
            frame[1] = s * 0.5 + white * 0.01;
        }
        port.process(Some(bus), &mut buf, now_ms(), &mut |_, ready| {
            event.set();
            let begin = Instant::now();
            while ready.is_some_and(|r| !r()) && begin.elapsed() < Duration::from_millis(4) {
                done.wait(1);
            }
        });
        let due = Duration::from_secs_f64(clock as f64 / RATE as f64);
        std::thread::sleep(due.saturating_sub(start.elapsed()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simpleeq_core::bus::ModulePort;

    #[test]
    fn plugins_stay_on_the_chosen_device() {
        let bus = Bus::new_boxed();
        let mut ports: Vec<_> = ["Headset (A)", "Microphone (B)"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let mut p = ModulePort::new(Kind::Input, 1 + i as u32, 48_000.0, 2, 480);
                p.attach(&bus, 48_000, name, now_ms());
                p
            })
            .collect();
        let mut play = |which: &[usize]| {
            for i in which {
                ports[*i].process(Some(&*bus), &mut [0.1; 960], now_ms(), &mut |_, _| {});
            }
        };
        let status = Status::new(-1);
        let mut lane = Lane::new(Kind::Input, status.clone(), channel().1, None);
        let follow = |name: &str, lane: &mut Lane| {
            *status.follow.lock().unwrap() = name.into();
            lane.looked = None;
            lane.choose(&bus);
            lane.current.map(|i| bus.slots[i].name())
        };
        play(&[0, 1]);
        assert_eq!(follow("", &mut lane).as_deref(), Some("Headset (A)"));
        assert_eq!(follow("Microphone (B)", &mut lane).as_deref(), Some("Microphone (B)"));
        assert_eq!(follow("Silent (C)", &mut lane), None, "no jump to a device nobody chose");
        assert_eq!(follow("Headset (A)", &mut lane).as_deref(), Some("Headset (A)"));
    }

    fn as_it_is() -> Arc<AtomicU32> {
        Arc::new(AtomicU32::new(1f32.to_bits()))
    }

    #[test]
    fn the_ear_plays_a_clean_tone_from_either_side() {
        use simpleeq_core::bus::RtParams;
        let shared: SharedBus = Arc::new(Mutex::new(Some(Arc::new(BusRef::Own(Bus::new_boxed())))));
        let bus = shared.lock().unwrap().clone().unwrap();
        bus.write_params(Kind::Input, &RtParams { enabled: 1, preamp: 0.5, ..Default::default() });
        let mut port = ModulePort::new(Kind::Input, 1, 48_000.0, 2, 480);
        port.attach(&bus, 48_000, "Microphone", now_ms());
        let status = Status::new(0);
        let after = Arc::new(AtomicBool::new(false));
        let mut audio = Audio {
            bus: shared,
            quit: Arc::default(),
            status: vec![status.clone(), status],
            cmds: vec![],
            threads: vec![],
        };
        let mut ear = audio.ear(Kind::Input, after.clone(), as_it_is(), 48_000);
        audio.threads.clear();
        let tone = |i: u64| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.8;
        let (mut n, mut heard) = (0u64, Vec::new());
        for block in 0..400 {
            bus.beat(now_ms());
            let mut buf: Vec<f32> = (0..480).flat_map(|i| [tone(n + i); 2]).collect();
            n += 480;
            port.process(Some(&bus), &mut buf, now_ms(), &mut |_, _| {});
            after.store(block >= 200, Relaxed);
            // The headphones run a little faster than the microphone.
            let mut out = vec![0.0; 480 + (block % 5 == 0) as usize];
            ear.fill(&mut out);
            heard.extend(out);
        }
        let loud = |x: &[f32]| x.iter().fold(0f32, |m, v| m.max(v.abs()));
        let (first, second) = (&heard[20_000..90_000], &heard[110_000..190_000]);
        assert!(
            (loud(first) - 0.8).abs() < 0.02 && (loud(second) - 0.4).abs() < 0.02,
            "{} {}",
            loud(first),
            loud(second)
        );
        // A gap or a jump would be far steeper than the tone itself.
        let steepest = |x: &[f32]| x.windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
        let limit = 0.8 * 440.0 * std::f32::consts::TAU / 48_000.0 * 1.1;
        assert!(steepest(&heard[2_000..]) < limit, "{} is a click", steepest(&heard[2_000..]));
    }

    #[test]
    #[ignore = "a measurement, not a check"]
    fn ear_cost() {
        let audio = Audio::start(true);
        std::thread::sleep(Duration::from_millis(500));
        let mut ear = audio.ear(Kind::Input, Arc::default(), as_it_is(), 48_000);
        let mut out = [0.0; 480];
        let start = Instant::now();
        for _ in 0..1_000 {
            ear.slot = None; // plays the same newest piece again
            ear.fill(&mut out);
        }
        let us = start.elapsed().as_secs_f64() * 1e6 / 1_000.0;
        assert!(ear.slot.is_some(), "there was nothing to play");
        println!("COST listening {us:.1} us for 10 ms of sound");
    }

    #[test]
    fn the_ear_is_as_loud_as_the_microphone() {
        use simpleeq_core::bus::RtParams;
        let shared: SharedBus = Arc::new(Mutex::new(Some(Arc::new(BusRef::Own(Bus::new_boxed())))));
        let bus = shared.lock().unwrap().clone().unwrap();
        bus.write_params(Kind::Input, &RtParams { enabled: 1, preamp: 0.5, ..Default::default() });
        let mut port = ModulePort::new(Kind::Input, 1, 48_000.0, 2, 480);
        port.attach(&bus, 48_000, "Microphone", now_ms());
        let status = Status::new(0);
        let (after, volume) = (Arc::new(AtomicBool::new(false)), as_it_is());
        let (cmds, threads) = (vec![], vec![]);
        let audio = Audio { bus: shared, quit: Arc::default(), status: vec![status.clone(), status], cmds, threads };
        let mut ear = audio.ear(Kind::Input, after.clone(), volume.clone(), 48_000);
        let mut n = 0u32;
        let mut listen = |level: f32, blocks: usize| {
            let mut top = 0f32;
            for block in 0..blocks {
                bus.beat(now_ms());
                let mut buf: Vec<f32> = (0..480).flat_map(|i| [((n + i) as f32 * 0.05).sin() * level; 2]).collect();
                n += 480;
                port.process(Some(&bus), &mut buf, now_ms(), &mut |_, _| {});
                let mut out = [0.0; 480];
                ear.fill(&mut out);
                if block + 10 > blocks {
                    top = out.iter().fold(top, |m, v| m.max(v.abs()));
                }
            }
            top
        };
        // Quiet stays quiet and loud stays loud, whatever came before.
        for level in [0.03, 0.4, 0.002, 0.03] {
            let heard = listen(level, 60);
            assert!((heard / level - 1.0).abs() < 0.03, "{level} is heard as {heard}");
        }
        after.store(true, Relaxed);
        assert!((listen(0.03, 60) / 0.015 - 1.0).abs() < 0.03, "SimpleEQ makes it half as loud here");
        // Until the user turns it up or down.
        volume.store(4f32.to_bits(), Relaxed);
        assert!((listen(0.03, 60) / 0.06 - 1.0).abs() < 0.03);
        assert!((0.7..1.0).contains(&listen(0.9, 60)), "not deafening");
        volume.store(0f32.to_bits(), Relaxed);
        assert!(listen(0.9, 100) < 1e-3);
    }
}
