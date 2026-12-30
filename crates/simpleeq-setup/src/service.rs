//! Restarts the Windows audio service, so it notices new effects.

use crate::registry::Result;
use crate::winreg::{explain, wide};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_NOT_ACTIVE, GetLastError};
use windows_sys::Win32::System::Services::*;

const TIMEOUT: Duration = Duration::from_secs(20);

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: opened by us, closed once.
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn last(what: &str) -> String {
    // SAFETY: no arguments.
    format!("{what}: {}", explain(unsafe { GetLastError() }))
}

fn state(s: &Handle) -> Result<u32> {
    // SAFETY: the buffer is exactly the structure asked for.
    unsafe {
        let mut p: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let size = size_of::<SERVICE_STATUS_PROCESS>() as u32;
        let mut need = 0;
        if QueryServiceStatusEx(s.0, SC_STATUS_PROCESS_INFO, (&raw mut p).cast(), size, &mut need) == 0 {
            return Err(last("Cannot query the audio service"));
        }
        Ok(p.dwCurrentState)
    }
}

fn wait_for(s: &Handle, want: u32) -> Result<()> {
    let start = Instant::now();
    while state(s)? != want {
        if start.elapsed() > TIMEOUT {
            return Err("The audio service did not respond in time. Restart the computer instead.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn stop(s: &Handle) -> Result<()> {
    // SAFETY: valid handle and out pointer.
    unsafe {
        let mut st: SERVICE_STATUS = std::mem::zeroed();
        if ControlService(s.0, SERVICE_CONTROL_STOP, &mut st) == 0 && GetLastError() != ERROR_SERVICE_NOT_ACTIVE {
            return Err(last("Cannot stop the audio service"));
        }
    }
    wait_for(s, SERVICE_STOPPED)
}

fn start(s: &Handle) -> Result<()> {
    // SAFETY: valid handle, no arguments.
    unsafe {
        if StartServiceW(s.0, 0, null()) == 0 && GetLastError() != ERROR_SERVICE_ALREADY_RUNNING {
            return Err(last("Cannot start the audio service"));
        }
    }
    wait_for(s, SERVICE_RUNNING)
}

pub fn restart_audio() -> Result<()> {
    // SAFETY: valid strings and handles; the dependents buffer is sized by the first call
    // and u64 storage gives it the needed alignment.
    unsafe {
        let manager = Handle(OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT));
        if manager.0.is_null() {
            return Err(last("Cannot reach the service manager"));
        }
        let access = SERVICE_QUERY_STATUS | SERVICE_START | SERVICE_STOP | SERVICE_ENUMERATE_DEPENDENTS;
        let open = |name: *const u16| Handle(OpenServiceW(manager.0, name, access));
        let audio = open(wide("Audiosrv").as_ptr());
        if audio.0.is_null() {
            return Err(last("Cannot open the audio service"));
        }

        let (mut need, mut count) = (0, 0);
        EnumDependentServicesW(audio.0, SERVICE_ACTIVE, null_mut(), 0, &mut need, &mut count);
        let mut buf = vec![0u64; (need as usize).div_ceil(8) + 1];
        let list = buf.as_mut_ptr() as *mut ENUM_SERVICE_STATUSW;
        let size = (buf.len() * 8) as u32;
        if EnumDependentServicesW(audio.0, SERVICE_ACTIVE, list, size, &mut need, &mut count) == 0 {
            return Err(last("Cannot list services that use audio"));
        }
        let dependents: Vec<Handle> =
            (0..count as usize).map(|i| open((*list.add(i)).lpServiceName)).filter(|h| !h.0.is_null()).collect();

        let stopped = dependents.iter().try_for_each(stop).and_then(|()| stop(&audio));
        // Whatever happened above, sound must come back.
        let started = start(&audio);
        for d in dependents.iter().rev() {
            let _ = start(d);
        }
        stopped.and(started)
    }
}
