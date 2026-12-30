//! The little COM that is needed to talk to audio devices.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::core::GUID;

/// COM on the current thread. Harmless when the thread already uses it in another mode.
pub struct Com(bool);

impl Com {
    pub fn init() -> Self {
        // SAFETY: balanced by Drop.
        Self(unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) } >= 0)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful call in `init`.
            unsafe { CoUninitialize() };
        }
    }
}

/// One reference to a COM object.
pub struct Object(pub *mut c_void);

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: Release is always slot 2.
        unsafe { method::<unsafe extern "system" fn(*mut c_void) -> u32>(self.0, 2)(self.0) };
    }
}

/// SAFETY: `object` must be live and `T` the exact type of its vtable entry `slot`.
pub unsafe fn method<T: Copy>(object: *mut c_void, slot: usize) -> T {
    const { assert!(size_of::<T>() == size_of::<usize>()) };
    unsafe { std::mem::transmute_copy(&*(*(object as *mut *const usize)).add(slot)) }
}

/// SAFETY: `p` must be a zero-terminated string allocated with CoTaskMemAlloc.
pub unsafe fn take_string(p: *mut u16) -> String {
    unsafe {
        let len = (0..).take_while(|i| *p.add(*i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        CoTaskMemFree(p.cast());
        s
    }
}

pub fn create_enumerator() -> Result<Object, i32> {
    const ENUMERATOR: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
    const IID: GUID = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
    let mut p = null_mut();
    // SAFETY: valid ids and out pointer.
    let hr = unsafe { CoCreateInstance(&ENUMERATOR, null_mut(), CLSCTX_ALL, &IID, &mut p) };
    if hr < 0 { Err(hr) } else { Ok(Object(p)) }
}
