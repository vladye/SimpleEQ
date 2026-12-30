//! VST2 effects. Only the small binary interface the host needs is described here.
#![allow(unsafe_op_in_unsafe_fn)]

use crate::audio::{Buffers, Slot, Unit};
use crate::library::{Exports, Library, read_exports};
use crate::window::{EditorWindow, set_client_size};
use crate::{Control, PluginInfo, blob};
use simpleeq_core::model::PluginFormat;
use std::cell::{Cell, UnsafeCell};
use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering::*};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

type Callback = unsafe extern "C" fn(*mut Effect, i32, i32, isize, *mut c_void, f32) -> isize;
type Main = unsafe extern "C" fn(Callback) -> *mut Effect;

#[repr(C)]
struct Effect {
    magic: i32,
    dispatcher: Option<unsafe extern "C" fn(*mut Effect, i32, i32, isize, *mut c_void, f32) -> isize>,
    old_process: usize,
    set_parameter: Option<unsafe extern "C" fn(*mut Effect, i32, f32)>,
    get_parameter: Option<unsafe extern "C" fn(*mut Effect, i32) -> f32>,
    programs: i32,
    params: i32,
    inputs: i32,
    outputs: i32,
    flags: i32,
    /// Reserved for the host: points to our `HostData`.
    host: isize,
    host2: isize,
    latency: i32,
    _qualities: [i32; 2],
    _io_ratio: f32,
    _object: *mut c_void,
    _user: *mut c_void,
    unique_id: i32,
    version: i32,
    process: Option<unsafe extern "C" fn(*mut Effect, *mut *mut f32, *mut *mut f32, i32)>,
    process_double: usize,
    _future: [u8; 56],
}

const MAGIC: i32 = 0x5673_7450; // "VstP"

mod flag {
    pub const EDITOR: i32 = 1;
    pub const REPLACING: i32 = 1 << 4;
    pub const CHUNKS: i32 = 1 << 5;
    pub const SYNTH: i32 = 1 << 8;
}

/// Host to plugin.
mod op {
    pub const OPEN: i32 = 0;
    pub const CLOSE: i32 = 1;
    pub const SET_PROGRAM: i32 = 2;
    pub const GET_PROGRAM: i32 = 3;
    pub const SET_SAMPLE_RATE: i32 = 10;
    pub const SET_BLOCK_SIZE: i32 = 11;
    pub const MAINS_CHANGED: i32 = 12;
    pub const EDIT_GET_RECT: i32 = 13;
    pub const EDIT_OPEN: i32 = 14;
    pub const EDIT_CLOSE: i32 = 15;
    pub const EDIT_IDLE: i32 = 19;
    pub const GET_CHUNK: i32 = 23;
    pub const SET_CHUNK: i32 = 24;
    pub const EFFECT_NAME: i32 = 45;
    pub const VENDOR: i32 = 47;
    pub const PRODUCT: i32 = 48;
    pub const START_PROCESS: i32 = 71;
    pub const STOP_PROCESS: i32 = 72;
}

/// Plugin to host.
mod ask {
    pub const AUTOMATE: i32 = 0;
    pub const VERSION: i32 = 1;
    pub const GET_TIME: i32 = 7;
    pub const IO_CHANGED: i32 = 13;
    pub const SIZE_WINDOW: i32 = 15;
    pub const SAMPLE_RATE: i32 = 16;
    pub const BLOCK_SIZE: i32 = 17;
    pub const PROCESS_LEVEL: i32 = 23;
    pub const AUTOMATION_STATE: i32 = 24;
    pub const VENDOR: i32 = 32;
    pub const PRODUCT: i32 = 33;
    pub const VENDOR_VERSION: i32 = 34;
    pub const CAN_DO: i32 = 37;
    pub const LANGUAGE: i32 = 38;
    pub const UPDATE_DISPLAY: i32 = 42;
    pub const BEGIN_EDIT: i32 = 43;
    pub const END_EDIT: i32 = 44;
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TimeInfo {
    sample_pos: f64,
    sample_rate: f64,
    nanoseconds: f64,
    ppq_pos: f64,
    tempo: f64,
    bar_start: f64,
    cycle_start: f64,
    cycle_end: f64,
    time_sig: [i32; 2],
    smpte: [i32; 2],
    to_next_clock: i32,
    flags: i32,
}

struct HostData {
    main_thread: u32,
    sample_rate: f32,
    max_block: usize,
    position: AtomicU64,
    /// One copy for the main thread and one for the audio thread.
    time: [UnsafeCell<TimeInfo>; 2],
    window: AtomicIsize,
    io_changed: AtomicBool,
}

thread_local! {
    /// Set while a plugin is being created and does not have its `host` field yet.
    static CREATING: Cell<*const HostData> = const { Cell::new(std::ptr::null()) };
}

unsafe extern "C" fn callback(fx: *mut Effect, what: i32, index: i32, value: isize, ptr: *mut c_void, _: f32) -> isize {
    let from_fx = if fx.is_null() { 0 } else { (*fx).host };
    let host = if from_fx != 0 { from_fx as *const HostData } else { CREATING.get() };
    let host = host.as_ref();
    let text = |s: &CStr| {
        if ptr.is_null() {
            return 0;
        }
        std::ptr::copy_nonoverlapping(s.as_ptr(), ptr as *mut c_char, s.count_bytes() + 1);
        1
    };
    match what {
        ask::AUTOMATE | ask::UPDATE_DISPLAY | ask::BEGIN_EDIT | ask::END_EDIT => 1,
        ask::VERSION => 2400,
        ask::GET_TIME => {
            let Some(h) = host else { return 0 };
            let cell = h.time[(GetCurrentThreadId() == h.main_thread) as usize].get();
            let (pos, sr, tempo) = (h.position.load(Relaxed) as f64, h.sample_rate as f64, 120.0);
            let beats = pos / sr * tempo / 60.0;
            *cell = TimeInfo {
                sample_pos: pos,
                sample_rate: sr,
                nanoseconds: pos / sr * 1e9,
                ppq_pos: beats,
                tempo,
                bar_start: (beats / 4.0).floor() * 4.0,
                time_sig: [4, 4],
                // playing, and which of the fields above are valid
                flags: 1 << 1 | 1 << 8 | 1 << 9 | 1 << 10 | 1 << 11 | 1 << 13,
                ..Default::default()
            };
            cell as isize
        }
        ask::IO_CHANGED => host.map_or(0, |h| {
            h.io_changed.store(true, Release);
            1
        }),
        ask::SIZE_WINDOW => {
            let Some(h) = host else { return 0 };
            let window = h.window.load(Relaxed);
            if window == 0 || GetCurrentThreadId() != h.main_thread {
                return 0;
            }
            set_client_size(window as _, index, value as i32);
            1
        }
        ask::SAMPLE_RATE => host.map_or(48_000, |h| h.sample_rate as isize),
        ask::BLOCK_SIZE => host.map_or(1024, |h| h.max_block as isize),
        // 1 = user interface thread, 2 = audio thread
        ask::PROCESS_LEVEL => host.map_or(1, |h| if GetCurrentThreadId() == h.main_thread { 1 } else { 2 }),
        ask::AUTOMATION_STATE => 1,
        ask::VENDOR | ask::PRODUCT => text(c"SimpleEQ"),
        ask::VENDOR_VERSION => 1000,
        ask::CAN_DO => {
            if ptr.is_null() {
                return 0;
            }
            let can = [c"sendVstTimeInfo", c"sizeWindow", c"startStopProcess", c"acceptIOChanges", c"supplyIdle"];
            can.contains(&CStr::from_ptr(ptr as *const c_char)) as isize
        }
        ask::LANGUAGE => 1,
        _ => 0,
    }
}

pub fn looks_right(e: &Exports) -> bool {
    // "main" alone is also what old plugins export.
    e.has("VSTPluginMain") || e.has("main")
}

/// The folder other hosts wrote to the registry.
pub fn registry_folder() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (wide("SOFTWARE\\VST"), wide("VSTPluginsPath"));
    let mut buf = [0u16; 512];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: the strings are zero terminated and `bytes` is the real buffer size.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status as u32 != 0 {
        return None;
    }
    let len = buf.iter().position(|c| *c == 0)?;
    (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

/// An open plugin. Dropping it closes the plugin, then unloads the library.
struct Instance {
    fx: *mut Effect,
    host: Box<HostData>,
    active: Cell<bool>,
    _library: Library,
}

impl Instance {
    fn open(path: &Path, sample_rate: f32, max_block: usize) -> Result<Self, String> {
        let exports = read_exports(path).ok_or("this file is not a Windows plugin")?;
        if !looks_right(&exports) {
            return Err("this file is not a VST2 plugin".into());
        }
        if !exports.x64 {
            return Err("32-bit plugins are not supported".into());
        }
        let library = Library::open(path)?;
        // SAFETY: this is the documented signature of the entry point.
        let main = unsafe { library.get::<Main>(c"VSTPluginMain").or_else(|| library.get::<Main>(c"main")) }
            .ok_or("this file is not a VST2 plugin")?;
        let host = Box::new(HostData {
            // SAFETY: no preconditions.
            main_thread: unsafe { GetCurrentThreadId() },
            sample_rate,
            max_block,
            position: AtomicU64::new(0),
            time: Default::default(),
            window: AtomicIsize::new(0),
            io_changed: AtomicBool::new(false),
        });
        CREATING.set(&*host);
        // SAFETY: `callback` handles every opcode, `host` is alive during the call.
        let fx = unsafe { main(callback) };
        CREATING.set(std::ptr::null());
        // SAFETY: a non-null result points to the plugin's effect structure.
        unsafe {
            if fx.is_null() || (*fx).magic != MAGIC || (*fx).dispatcher.is_none() {
                return Err("the plugin refused to start".into());
            }
            (*fx).host = &*host as *const HostData as isize;
        }
        let me = Self { fx, host, active: Cell::new(false), _library: library };
        me.call(op::OPEN, 0, 0, null_mut(), 0.0);
        Ok(me)
    }

    fn fx(&self) -> &Effect {
        // SAFETY: valid until effClose, which only happens in drop.
        unsafe { &*self.fx }
    }

    fn call(&self, what: i32, index: i32, value: isize, ptr: *mut c_void, opt: f32) -> isize {
        // SAFETY: `open` checked the dispatcher; callers pass what the opcode wants.
        unsafe { self.fx().dispatcher.map_or(0, |d| d(self.fx, what, index, value, ptr, opt)) }
    }

    fn text(&self, what: i32) -> String {
        // The limit is 64, but many plugins write more.
        let mut buf = [0u8; 1024];
        self.call(what, 0, 0, buf.as_mut_ptr().cast(), 0.0);
        let len = buf.iter().position(|b| *b == 0).unwrap_or(0);
        String::from_utf8_lossy(&buf[..len]).trim().to_string()
    }

    fn set_active(&self, on: bool) {
        if self.active.replace(on) == on {
            return;
        }
        if on {
            self.call(op::MAINS_CHANGED, 0, 1, null_mut(), 0.0);
            self.call(op::START_PROCESS, 0, 0, null_mut(), 0.0);
        } else {
            self.call(op::STOP_PROCESS, 0, 0, null_mut(), 0.0);
            self.call(op::MAINS_CHANGED, 0, 0, null_mut(), 0.0);
        }
    }

    fn audio(&self) -> Result<Box<dyn Unit>, String> {
        let fx = self.fx();
        let (ins, outs) = (fx.inputs, fx.outputs);
        if !(1..=64).contains(&ins) || !(1..=64).contains(&outs) {
            return Err("this plugin has no audio input or output".into());
        }
        let process = fx.process.filter(|_| fx.flags & flag::REPLACING != 0);
        Ok(Box::new(Audio {
            fx: self.fx,
            host: &*self.host,
            process: process.ok_or("this plugin is too old")?,
            // Inputs beyond the first pair are usually a side chain.
            buffers: Buffers::new(ins as usize, outs as usize, ins as usize, outs as usize, self.host.max_block),
        }))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.set_active(false);
        self.call(op::CLOSE, 0, 0, null_mut(), 0.0);
    }
}

struct Audio {
    fx: *mut Effect,
    host: *const HostData,
    process: unsafe extern "C" fn(*mut Effect, *mut *mut f32, *mut *mut f32, i32),
    buffers: Buffers,
}

// SAFETY: VST2 processes on another thread by design. The pointers stay valid
// because `Vst2` empties the slot before it closes the plugin.
unsafe impl Send for Audio {}

impl Unit for Audio {
    fn buffers(&mut self) -> &mut Buffers {
        &mut self.buffers
    }

    fn run(&mut self, frames: usize) -> bool {
        // SAFETY: see above; the buffers match the channel counts of the plugin.
        unsafe {
            (self.process)(self.fx, self.buffers.ins.as_mut_ptr(), self.buffers.outs.as_mut_ptr(), frames as i32);
            (*self.host).position.fetch_add(frames as u64, Relaxed);
        }
        true
    }
}

pub fn probe(path: &Path) -> Result<Vec<PluginInfo>, String> {
    let p = Instance::open(path, 48_000.0, 1024)?;
    let name = [p.text(op::EFFECT_NAME), p.text(op::PRODUCT)].into_iter().find(|s| !s.is_empty());
    let stem = || path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    Ok(vec![PluginInfo {
        format: PluginFormat::Vst2,
        path: path.to_string_lossy().into_owned(),
        class_id: String::new(),
        name: name.unwrap_or_else(stem),
        vendor: p.text(op::VENDOR),
        is_instrument: p.fx().flags & flag::SYNTH != 0,
    }])
}

pub struct Vst2 {
    slot: Arc<Slot>,
    plugin: Instance,
}

pub fn load(path: &Path, sample_rate: f32, max_block: usize, state: &[&[u8]]) -> Result<(Vst2, Arc<Slot>), String> {
    let plugin = Instance::open(path, sample_rate, max_block)?;
    plugin.call(op::SET_SAMPLE_RATE, 0, 0, null_mut(), sample_rate);
    plugin.call(op::SET_BLOCK_SIZE, 0, max_block as isize, null_mut(), 0.0);
    if !state.is_empty() {
        restore(&plugin, state)?;
    }
    let audio = plugin.audio()?;
    plugin.set_active(true);
    let slot = Arc::new(Slot::new(audio));
    Ok((Vst2 { slot: slot.clone(), plugin }, slot))
}

const CHUNK: &[u8] = b"2C";
const PARAMS: &[u8] = b"2P";

fn restore(p: &Instance, parts: &[&[u8]]) -> Result<(), String> {
    let &[kind, id, program, data] = parts else { return Err("these settings are not for a VST2 plugin".into()) };
    if id != p.fx().unique_id.to_le_bytes() {
        return Err("these settings belong to another plugin".into());
    }
    let program = program.try_into().map(i32::from_le_bytes).unwrap_or(0);
    if (0..p.fx().programs).contains(&program) {
        p.call(op::SET_PROGRAM, 0, program as isize, null_mut(), 0.0);
    }
    if kind == CHUNK && p.fx().flags & flag::CHUNKS != 0 {
        let mut data = data.to_vec();
        p.call(op::SET_CHUNK, 0, data.len() as isize, data.as_mut_ptr().cast(), 0.0);
    } else if kind == PARAMS {
        for (i, v) in data.as_chunks::<4>().0.iter().enumerate().take(p.fx().params.max(0) as usize) {
            let v = f32::from_le_bytes(*v);
            if let Some(set) = p.fx().set_parameter.filter(|_| v.is_finite()) {
                // SAFETY: the index is below the plugin's parameter count.
                unsafe { set(p.fx, i as i32, v) };
            }
        }
    }
    Ok(())
}

impl Control for Vst2 {
    fn state(&self) -> Vec<u8> {
        let p = &self.plugin;
        let id = p.fx().unique_id.to_le_bytes();
        let program = (p.call(op::GET_PROGRAM, 0, 0, null_mut(), 0.0) as i32).to_le_bytes();
        if p.fx().flags & flag::CHUNKS != 0 {
            let mut data: *mut c_void = null_mut();
            let len = p.call(op::GET_CHUNK, 0, 0, (&mut data as *mut *mut c_void).cast(), 0.0);
            if !data.is_null() && (1..=1 << 28).contains(&len) {
                // SAFETY: the plugin keeps the chunk alive until the next call into it.
                let chunk = unsafe { std::slice::from_raw_parts(data as *const u8, len as usize) };
                return blob::pack(&[CHUNK, &id, &program, chunk]);
            }
        }
        let get = |i| p.fx().get_parameter.map_or(0.0, |g| unsafe { g(p.fx, i) });
        let values: Vec<u8> = (0..p.fx().params.clamp(0, 65_536)).flat_map(|i| get(i).to_le_bytes()).collect();
        blob::pack(&[PARAMS, &id, &program, &values])
    }

    fn latency(&self) -> usize {
        self.plugin.fx().latency.max(0) as usize
    }

    fn has_editor(&self) -> bool {
        self.plugin.fx().flags & flag::EDITOR != 0
    }

    fn attach(&mut self, window: &EditorWindow) -> Result<(), String> {
        let p = &self.plugin;
        // Some plugins know their size only after opening, so it is asked twice.
        let resize = || {
            let mut rect: *const [i16; 4] = std::ptr::null();
            p.call(op::EDIT_GET_RECT, 0, 0, (&mut rect as *mut *const [i16; 4]).cast(), 0.0);
            // SAFETY: the plugin returns a pointer to its own rectangle or nothing.
            if let Some([top, left, bottom, right]) = unsafe { rect.as_ref() }.copied()
                && right > left
                && bottom > top
            {
                set_client_size(window.hwnd(), right as i32 - left as i32, bottom as i32 - top as i32);
            }
        };
        p.host.window.store(window.hwnd() as isize, Relaxed);
        resize();
        // The return value is unreliable: many plugins say 0 and work.
        p.call(op::EDIT_OPEN, 0, 0, window.hwnd().cast(), 0.0);
        resize();
        Ok(())
    }

    fn detach(&mut self) {
        self.plugin.call(op::EDIT_CLOSE, 0, 0, null_mut(), 0.0);
        self.plugin.host.window.store(0, Relaxed);
    }

    fn idle(&mut self) {
        if self.plugin.host.window.load(Relaxed) != 0 {
            self.plugin.call(op::EDIT_IDLE, 0, 0, null_mut(), 0.0);
        }
        if self.plugin.host.io_changed.swap(false, AcqRel) {
            let mut audio = self.slot.lock();
            self.plugin.set_active(false);
            *audio = self.plugin.audio().ok();
            self.plugin.set_active(true);
        }
    }
}

impl Drop for Vst2 {
    fn drop(&mut self) {
        // From here on the processor passes audio through.
        *self.slot.lock() = None;
    }
}
