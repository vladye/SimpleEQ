//! Keeps a device running, and checks that SimpleEQ really processes it.
//!
//! Windows runs effects only while a program plays or records. A `Listener` is
//! such a program: it plays silence, or opens the microphone and ignores what
//! it hears.

use crate::com::{Com, create_enumerator, method};
use crate::winreg::wide;
use simpleeq_core::bus::{BUS_NAME, Bus, Kind};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};
use windows_sys::Win32::System::Memory::{FILE_MAP_READ, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::core::GUID;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Opening,
    Running,
    /// Windows refused, with its error code.
    Failed(i32),
}

struct Shared {
    stop: AtomicBool,
    state: Mutex<State>,
}

/// Runs until dropped and reconnects by itself when the audio service restarts.
pub struct Listener(Arc<Shared>);

impl Listener {
    pub fn new(id: &str, kind: Kind) -> Self {
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), state: Mutex::new(State::Opening) });
        let (s, id) = (shared.clone(), id.to_string());
        std::thread::spawn(move || {
            let _com = Com::init();
            while !s.stop.load(Relaxed) {
                match Client::start(&id, kind) {
                    Ok(client) => {
                        *s.state.lock().unwrap() = State::Running;
                        while !s.stop.load(Relaxed) && client.is_alive() {
                            std::thread::sleep(Duration::from_millis(150));
                        }
                    }
                    Err(code) => *s.state.lock().unwrap() = State::Failed(code),
                }
                if !s.stop.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(400));
                }
            }
        });
        Self(shared)
    }

    pub fn state(&self) -> State {
        self.0.state.lock().unwrap().clone()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}

/// A started IAudioClient in shared mode.
struct Client(*mut c_void);

impl Client {
    fn start(id: &str, kind: Kind) -> Result<Self, i32> {
        const IID_AUDIO_CLIENT: GUID = GUID::from_u128(0x1CB9AD4C_DBFA_4C32_B178_C2F568A703B2);
        type GetDevice = unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> i32;
        type Activate =
            unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32;
        type GetMixFormat = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32;
        type Initialize = unsafe extern "system" fn(*mut c_void, i32, u32, i64, i64, *const c_void, *const GUID) -> i32;
        type Start = unsafe extern "system" fn(*mut c_void) -> i32;
        let flow = if kind == Kind::Input { 1 } else { 0 };
        let full = wide(&format!("{{0.0.{flow}.00000000}}.{id}"));
        // SAFETY: vtable slots from mmdeviceapi.h and audioclient.h, counted from QueryInterface = 0:
        // IMMDeviceEnumerator::GetDevice 5; IMMDevice::Activate 3; IAudioClient::Initialize 3,
        // GetMixFormat 8, Start 10. Every result is checked and every reference released.
        unsafe {
            let enumerator = create_enumerator()?;
            let mut device = null_mut();
            let hr = method::<GetDevice>(enumerator.0, 5)(enumerator.0, full.as_ptr(), &mut device);
            if hr < 0 {
                return Err(hr);
            }
            let device = crate::com::Object(device);
            let mut client = null_mut();
            let hr = method::<Activate>(device.0, 3)(device.0, &IID_AUDIO_CLIENT, CLSCTX_ALL, null(), &mut client);
            if hr < 0 {
                return Err(hr);
            }
            let client = Client(client);
            let mut format = null_mut();
            let hr = method::<GetMixFormat>(client.0, 8)(client.0, &mut format);
            if hr < 0 {
                return Err(hr);
            }
            const SHARED: i32 = 0;
            const BUFFER_100NS: i64 = 2_000_000;
            let hr = method::<Initialize>(client.0, 3)(client.0, SHARED, 0, BUFFER_100NS, 0, format, null());
            CoTaskMemFree(format);
            if hr < 0 {
                return Err(hr);
            }
            let hr = method::<Start>(client.0, 10)(client.0);
            if hr < 0 { Err(hr) } else { Ok(client) }
        }
    }

    /// False once the device or the audio service has gone away.
    fn is_alive(&self) -> bool {
        type GetPadding = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;
        let mut n = 0;
        // SAFETY: IAudioClient::GetCurrentPadding is slot 6.
        unsafe { method::<GetPadding>(self.0, 6)(self.0, &mut n) >= 0 }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        type Stop = unsafe extern "system" fn(*mut c_void) -> i32;
        // SAFETY: IAudioClient::Stop is slot 11, Release is slot 2.
        unsafe {
            method::<Stop>(self.0, 11)(self.0);
            method::<unsafe extern "system" fn(*mut c_void) -> u32>(self.0, 2)(self.0);
        }
    }
}

/// Runs the device for a moment and looks for SimpleEQ on it. `None` when the
/// device could not be opened at all, so there is nothing to conclude.
pub fn is_heard(id: &str, kind: Kind, full_name: &str) -> Option<bool> {
    // SAFETY: no preconditions.
    let begin = unsafe { GetTickCount() };
    let listener = Listener::new(id, kind);
    let start = Instant::now();
    let mut running_since = None;
    while start.elapsed() < Duration::from_secs(9) {
        std::thread::sleep(Duration::from_millis(100));
        if listener.state() == State::Running {
            let since = *running_since.get_or_insert_with(Instant::now);
            if on_bus(kind, full_name, begin) {
                return Some(true);
            }
            if since.elapsed() > Duration::from_secs(3) {
                return Some(false);
            }
        }
    }
    running_since.map(|_| false)
}

fn on_bus(kind: Kind, full_name: &str, begin: u32) -> bool {
    let name = wide(BUS_NAME);
    // SAFETY: read-only view of size_of::<Bus>() bytes, all atomics, unmapped before returning.
    unsafe {
        let mapping = OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr());
        if mapping.is_null() {
            return false;
        }
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, size_of::<Bus>());
        let mut found = false;
        if !view.Value.is_null() {
            let bus = &*(view.Value as *const Bus);
            found = bus.is_valid()
                && bus
                    .slots
                    .iter()
                    .any(|s| s.kind() == kind && crate::same_device(full_name, &s.name()) && s.ran_since(begin));
            UnmapViewOfFile(view);
        }
        CloseHandle(mapping);
        found
    }
}
