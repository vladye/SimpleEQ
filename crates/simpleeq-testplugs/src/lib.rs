//! A gain effect as VST2 and VST3 in one DLL, used only by the tests of `simpleeq-host`.
//!
//! The editor is an empty child window that obeys messages, so a test can play the user:
//! `SET_GAIN` (wparam = thousandths), `RESIZE` (wparam x lparam), `NEW_LATENCY` (wparam).

mod v2;
mod v3;

use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleExW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const SET_GAIN: u32 = WM_APP + 1;
pub const RESIZE: u32 = WM_APP + 2;
pub const NEW_LATENCY: u32 = WM_APP + 3;

pub const VST2_NAME: &str = "SimpleEQ Test Two";
pub const VST3_NAME: &str = "SimpleEQ Test Three";
pub const VST3_SINGLE_NAME: &str = "SimpleEQ Test Single";
pub const VENDOR: &str = "SimpleEQ";
pub const EDITOR_SIZE: (i32, i32) = (320, 200);
/// What the VST3 component reports after a message from its controller.
pub const LATENCY: usize = 42;

type OnMessage = Box<dyn Fn(u32, usize, isize)>;

/// The window class must belong to this DLL: the tests load several copies at once.
fn this_dll() -> *mut c_void {
    let mut h = null_mut();
    let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | 2; // 2: keep the reference count
    // SAFETY: with this flag the "name" is any address inside the module.
    unsafe { GetModuleHandleExW(flags, this_dll as *const u16, &mut h) };
    h as _
}

struct Editor {
    hwnd: HWND,
    on_message: *mut OnMessage,
}

impl Editor {
    fn open(parent: *mut c_void, on_message: OnMessage) -> Option<Self> {
        let name: Vec<u16> = "SimpleEQTestEditor\0".encode_utf16().collect();
        let on_message = Box::into_raw(Box::new(on_message));
        // SAFETY: plain child window; the callback box is freed in drop.
        unsafe {
            let instance = this_dll();
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: name.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&class);
            let (w, h) = EDITOR_SIZE;
            let style = WS_CHILD | WS_VISIBLE;
            let hwnd = CreateWindowExW(
                0,
                name.as_ptr(),
                name.as_ptr(),
                style,
                0,
                0,
                w,
                h,
                parent as _,
                null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                drop(Box::from_raw(on_message));
                return None;
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, on_message as isize);
            Some(Self { hwnd, on_message })
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        // SAFETY: created in open; the class goes too, as its code is about to unload.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
            drop(Box::from_raw(self.on_message));
            let name: Vec<u16> = "SimpleEQTestEditor\0".encode_utf16().collect();
            UnregisterClassW(name.as_ptr(), this_dll());
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let on_message = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const OnMessage).as_ref();
        if let (Some(f), SET_GAIN..=NEW_LATENCY) = (on_message, msg) {
            f(msg, wp, lp);
            return 1;
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
