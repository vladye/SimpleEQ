//! The bus in shared memory. The module knows nothing but what the running app
//! writes there: no files, no settings of its own.

use simpleeq_core::bus::{BUS_NAME, Bus, DONE_PREFIX, EVENT_PREFIX, Kind, MAGIC, SLOTS};
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering::Acquire;
use std::time::Duration;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE,
    UnmapViewOfFile,
};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, RegCloseKey, RegOpenKeyExW};
use windows_sys::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, SetEvent, SetWaitableTimer,
    TIMER_ALL_ACCESS, WaitForMultipleObjects,
};

// Nobody from the network; full access for the system and the audio service; the
// logged-on user may read and write. The medium label lets ordinary (not
// elevated) programs of that user write, but not sandboxed low-integrity ones.
const MEMORY_SDDL: &str = "D:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;LS)(A;;GRGW;;;IU)S:(ML;;NW;;;ME)";
// 0x100003 = SYNCHRONIZE | EVENT_MODIFY_STATE | EVENT_QUERY_STATE
const EVENT_SDDL: &str = "D:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;LS)(A;;0x100003;;;IU)S:(ML;;NW;;;ME)";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Debug builds can be pointed at a private namespace, so tests need no rights
/// and never meet a really installed SimpleEQ.
fn object_name(name: &str) -> String {
    #[cfg(debug_assertions)]
    if let Ok(prefix) = std::env::var("SIMPLEEQ_TEST_NAMESPACE") {
        return name.replace("Global\\", &prefix);
    }
    name.to_string()
}

struct Descriptor(*mut std::ffi::c_void);

impl Descriptor {
    fn new(sddl: &str) -> Option<Self> {
        let mut sd = null_mut();
        // SAFETY: valid zero-terminated string and out pointer.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(sddl).as_ptr(), 1, &mut sd, null_mut())
        };
        (ok != 0).then_some(Self(sd))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by the system with LocalAlloc.
        unsafe { LocalFree(self.0 as _) };
    }
}

pub struct Shared {
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    events: [HANDLE; SLOTS],
    done: [HANDLE; SLOTS],
    timer: HANDLE,
}

// SAFETY: kernel handles and memory made of atomics only.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    /// Creates the bus or joins the one that exists. `None` leaves the EQ working alone.
    pub fn open() -> Option<Self> {
        let memory_sd = Descriptor::new(MEMORY_SDDL)?;
        let event_sd = Descriptor::new(EVENT_SDDL)?;
        let name = wide(&object_name(BUS_NAME));
        let size = size_of::<Bus>();
        // SAFETY: arguments outlive the calls; every handle is checked and owned by `shared`,
        // whose Drop accepts null handles.
        unsafe {
            let mapping = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                &memory_sd.attributes(),
                PAGE_READWRITE,
                (size as u64 >> 32) as u32,
                size as u32,
                name.as_ptr(),
            );
            if mapping.is_null() {
                return None;
            }
            // Fails when an existing section is smaller than our Bus.
            let view = MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, size);
            let mut shared =
                Self { mapping, view, events: [null_mut(); SLOTS], done: [null_mut(); SLOTS], timer: null_mut() };
            if shared.view.Value.is_null() {
                return None;
            }
            match shared.bus().magic.load(Acquire) {
                0 => shared.bus().init(),
                MAGIC => {}
                _ => return None,
            }
            if !shared.bus().is_valid() {
                return None;
            }
            for (list, prefix) in [(&mut shared.events, EVENT_PREFIX), (&mut shared.done, DONE_PREFIX)] {
                for (i, event) in list.iter_mut().enumerate() {
                    let name = wide(&object_name(&format!("{prefix}{i}")));
                    *event = CreateEventW(&event_sd.attributes(), 0, 0, name.as_ptr());
                }
            }
            // Ordinary timeouts can be 15 ms late, far too much here.
            let precise = CREATE_WAITABLE_TIMER_HIGH_RESOLUTION;
            shared.timer = CreateWaitableTimerExW(null(), null(), precise, TIMER_ALL_ACCESS);
            if shared.timer.is_null() || shared.events.iter().chain(&shared.done).any(|e| e.is_null()) {
                return None;
            }
            Some(shared)
        }
    }

    pub fn bus(&self) -> &Bus {
        // SAFETY: the view is mapped for the lifetime of self, is page aligned and at
        // least size_of::<Bus>() long; Bus is all atomics, so foreign writes are fine.
        unsafe { &*(self.view.Value as *const Bus) }
    }

    /// Wakes the app. With `ready` given, waits until it holds, but no longer than `budget`.
    pub fn wake(&self, slot: usize, ready: Option<&dyn Fn() -> bool>, budget: Duration) {
        let (Some(event), Some(done)) = (self.events.get(slot), self.done.get(slot)) else { return };
        // SAFETY: open handles; the due time is a relative one in 100 ns units.
        unsafe {
            SetEvent(*event);
            let Some(ready) = ready else { return };
            let due = -(budget.as_nanos() as i64 / 100).max(1);
            if SetWaitableTimer(self.timer, &due, 0, None, null(), 0) == 0 {
                return;
            }
            let handles = [*done, self.timer];
            // An old "done" signal may still be pending, hence the loop.
            while !ready() && WaitForMultipleObjects(2, handles.as_ptr(), 0, 20) == 0 {}
        }
    }
}
impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: closes what `open` opened, once.
        unsafe {
            let all = self.events.iter().chain(&self.done).chain([&self.timer]);
            for e in all.filter(|e| !e.is_null()) {
                CloseHandle(*e);
            }
            if !self.view.Value.is_null() {
                UnmapViewOfFile(self.view);
            }
            CloseHandle(self.mapping);
        }
    }
}

/// Whether the endpoint with this GUID is a microphone or another input.
pub fn kind_of(endpoint: &str) -> Kind {
    #[cfg(debug_assertions)]
    if std::env::var("SIMPLEEQ_TEST_INPUT").is_ok_and(|id| id == endpoint) {
        return Kind::Input;
    }
    let key = wide(&format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\{endpoint}"));
    let mut h = null_mut();
    // SAFETY: valid string and out pointer; the key is closed when it was opened.
    unsafe {
        if endpoint.is_empty() || RegOpenKeyExW(HKEY_LOCAL_MACHINE, key.as_ptr(), 0, KEY_QUERY_VALUE, &mut h) != 0 {
            return Kind::Output;
        }
        RegCloseKey(h);
    }
    Kind::Input
}
