//! Plays sound from a callback on the default output device, with little delay.

use crate::com::{Com, Object, create_enumerator, method};
use simpleeq_core::bus::Kind;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Com::CLSCTX_ALL;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL, WaitForSingleObject,
};
use windows_sys::core::GUID;

/// Runs until dropped, and moves along when the default device changes.
pub struct Player {
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// `fill` gets a mono buffer to fill, about a hundred times a second.
    pub fn start(sample_rate: u32, mut fill: impl FnMut(&mut [f32]) + Send + 'static) -> Self {
        let (stop, failed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (stopped, broken) = (stop.clone(), failed.clone());
        let thread = std::thread::spawn(move || {
            let _com = Com::init();
            // SAFETY: the pseudo handle is always valid.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
            while !stopped.load(Relaxed) {
                match Output::open(sample_rate) {
                    Ok(output) => {
                        broken.store(false, Relaxed);
                        output.run(&stopped, &mut fill);
                    }
                    Err(_) => {
                        broken.store(true, Relaxed);
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            }
        });
        Self { stop, failed, thread: Some(thread) }
    }

    /// The device cannot be opened, for example because a program has it to itself.
    pub fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Event(HANDLE);
impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        unsafe { CloseHandle(self.0) };
    }
}

/// WAVEFORMATEX, which has no padding.
#[repr(C, packed)]
struct Format {
    tag: u16,
    channels: u16,
    sample_rate: u32,
    bytes_per_second: u32,
    frame_bytes: u16,
    bits: u16,
    extra: u16,
}

type Plain = unsafe extern "system" fn(*mut c_void) -> i32;
type GetNumber = unsafe extern "system" fn(*mut c_void, *mut u32) -> i32;

struct Output {
    // Released in this order.
    render: Object,
    client: Object,
    event: Event,
    frames: u32,
    device: Option<String>,
}

impl Output {
    fn open(sample_rate: u32) -> Result<Self, i32> {
        const IID_AUDIO_CLIENT: GUID = GUID::from_u128(0x1CB9AD4C_DBFA_4C32_B178_C2F568A703B2);
        const IID_RENDER_CLIENT: GUID = GUID::from_u128(0xF294ACFC_3146_4483_A7BF_ADDCA7C260E2);
        type GetDefault = unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32;
        type Activate =
            unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32;
        type Initialize = unsafe extern "system" fn(*mut c_void, i32, u32, i64, i64, *const Format, *const GUID) -> i32;
        type SetEvent = unsafe extern "system" fn(*mut c_void, HANDLE) -> i32;
        type GetService = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
        const SHARED: i32 = 0;
        const EVENT_CALLBACK: u32 = 0x0004_0000;
        /// Windows converts to the format of the device.
        const CONVERT: u32 = 0x8000_0000 | 0x0800_0000;
        const BUFFER_100NS: i64 = 200_000;
        let check = |hr: i32| if hr < 0 { Err(hr) } else { Ok(()) };
        let format = Format {
            tag: 3, // float
            channels: 2,
            sample_rate,
            bytes_per_second: sample_rate * 8,
            frame_bytes: 8,
            bits: 32,
            extra: 0,
        };
        // SAFETY: vtable slots from mmdeviceapi.h and audioclient.h, counted from QueryInterface = 0:
        // IMMDeviceEnumerator::GetDefaultAudioEndpoint 4; IMMDevice::Activate 3; IAudioClient::Initialize 3,
        // GetBufferSize 4, Start 10, SetEventHandle 13, GetService 14. Every result is checked.
        unsafe {
            let enumerator = create_enumerator()?;
            let mut p = null_mut();
            check(method::<GetDefault>(enumerator.0, 4)(enumerator.0, 0, 0, &mut p))?;
            let device = Object(p);
            let mut p = null_mut();
            check(method::<Activate>(device.0, 3)(device.0, &IID_AUDIO_CLIENT, CLSCTX_ALL, null(), &mut p))?;
            let client = Object(p);
            let flags = EVENT_CALLBACK | CONVERT;
            check(method::<Initialize>(client.0, 3)(client.0, SHARED, flags, BUFFER_100NS, 0, &format, null()))?;
            let event = Event(CreateEventW(null(), 0, 0, null()));
            check(method::<SetEvent>(client.0, 13)(client.0, event.0))?;
            let mut frames = 0;
            check(method::<GetNumber>(client.0, 4)(client.0, &mut frames))?;
            let mut p = null_mut();
            check(method::<GetService>(client.0, 14)(client.0, &IID_RENDER_CLIENT, &mut p))?;
            let render = Object(p);
            check(method::<Plain>(client.0, 10)(client.0))?;
            Ok(Self { render, client, event, frames, device: crate::default_device(Kind::Output) })
        }
    }

    /// Returns when it has to stop, or to be opened again.
    fn run(&self, stop: &AtomicBool, fill: &mut impl FnMut(&mut [f32])) {
        type GetBuffer = unsafe extern "system" fn(*mut c_void, u32, *mut *mut f32) -> i32;
        type ReleaseBuffer = unsafe extern "system" fn(*mut c_void, u32, u32) -> i32;
        let mut mono = vec![0f32; self.frames as usize];
        let mut looked = Instant::now();
        while !stop.load(Relaxed) {
            if looked.elapsed() > Duration::from_secs(1) {
                looked = Instant::now();
                if crate::default_device(Kind::Output) != self.device {
                    return;
                }
            }
            // SAFETY: IAudioClient::GetCurrentPadding 6; IAudioRenderClient::GetBuffer 3 and
            // ReleaseBuffer 4. Windows hands out room for `free` frames of two floats.
            unsafe {
                WaitForSingleObject(self.event.0, 100);
                let mut waiting = 0;
                if method::<GetNumber>(self.client.0, 6)(self.client.0, &mut waiting) < 0 {
                    return;
                }
                let free = self.frames.saturating_sub(waiting);
                if free == 0 {
                    continue;
                }
                let mut to = null_mut();
                if method::<GetBuffer>(self.render.0, 3)(self.render.0, free, &mut to) < 0 || to.is_null() {
                    return;
                }
                let mono = &mut mono[..free as usize];
                fill(mono);
                for (i, v) in mono.iter().enumerate() {
                    to.add(i * 2).write(*v);
                    to.add(i * 2 + 1).write(*v);
                }
                if method::<ReleaseBuffer>(self.render.0, 4)(self.render.0, free, 0) < 0 {
                    return;
                }
            }
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: IAudioClient::Stop is slot 11.
        unsafe { method::<Plain>(self.client.0, 11)(self.client.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    #[test]
    #[ignore = "opens the real output device, plays silence"]
    fn plays_in_real_time() {
        let count = Arc::new(AtomicU64::new(0));
        let n = count.clone();
        let player = Player::start(48_000, move |out| {
            out.fill(0.0);
            n.fetch_add(out.len() as u64, Relaxed);
        });
        std::thread::sleep(Duration::from_millis(500));
        let (a, t) = (count.load(Relaxed), Instant::now());
        std::thread::sleep(Duration::from_secs(2));
        let rate = (count.load(Relaxed) - a) as f64 / t.elapsed().as_secs_f64();
        assert!(!player.failed() && (rate - 48_000.0).abs() < 1_500.0, "{rate} frames a second");
        drop(player);
        let after = count.load(Relaxed);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(count.load(Relaxed), after, "it stops when dropped");
    }
}
