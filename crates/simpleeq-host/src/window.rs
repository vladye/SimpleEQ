//! The top-level window a plugin editor lives in.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

type SizeFn = Box<dyn Fn(i32, i32)>;
type ScaleFn = Box<dyn Fn(f32)>;
type FitFn = Box<dyn Fn(i32, i32) -> (i32, i32)>;

#[derive(Default)]
struct Shared {
    /// The user pressed X. The window is hidden and gets destroyed on the next idle.
    closed: Cell<bool>,
    /// We are resizing it ourselves, so the plugin must not be told again.
    own_resize: Cell<bool>,
    resized: RefCell<Option<SizeFn>>,
    fit: RefCell<Option<FitFn>>,
    scaled: RefCell<Option<ScaleFn>>,
}

pub struct EditorWindow {
    hwnd: HWND,
    shared: Rc<Shared>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().filter(|c| *c != 0).chain([0]).collect()
}

fn class_name() -> *const u16 {
    static NAME: OnceLock<Vec<u16>> = OnceLock::new();
    NAME.get_or_init(|| {
        let name = wide("SimpleEQPluginEditor");
        // SAFETY: a zeroed WNDCLASSW is valid, `name` lives on in the static.
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: GetModuleHandleW(std::ptr::null()),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: GetStockObject(BLACK_BRUSH) as _,
                lpszClassName: name.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&class);
        }
        name
    })
    .as_ptr()
}

impl EditorWindow {
    /// Creates it hidden; call `show` once the plugin is inside.
    pub fn new(title: &str) -> Result<Self, String> {
        let shared = Rc::new(Shared::default());
        let title = wide(title);
        // SAFETY: plain window creation. The user data pointer stays valid until
        // `drop`, which clears it before the Rc goes away.
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                class_name(),
                title.as_ptr(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                480,
                320,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return Err(format!("no window: {}", std::io::Error::last_os_error()));
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&shared) as isize);
            let dark = 1i32;
            const USE_IMMERSIVE_DARK_MODE: u32 = 20;
            DwmSetWindowAttribute(hwnd, USE_IMMERSIVE_DARK_MODE as _, &dark as *const _ as *const c_void, 4);
            Ok(Self { hwnd, shared })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_open(&self) -> bool {
        !self.shared.closed.get()
    }

    pub fn scale(&self) -> f32 {
        // SAFETY: the window exists as long as self.
        unsafe { GetDpiForWindow(self.hwnd) as f32 / 96.0 }
    }

    /// Lets the user drag the border. `fit` corrects a wanted client size and
    /// `resized` tells the plugin about the new one.
    pub fn make_resizable(&self, fit: FitFn, resized: SizeFn) {
        *self.shared.fit.borrow_mut() = Some(fit);
        *self.shared.resized.borrow_mut() = Some(resized);
        // SAFETY: the window exists as long as self.
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE);
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, style | (WS_THICKFRAME | WS_MAXIMIZEBOX) as isize);
        }
    }

    pub fn on_scale(&self, f: ScaleFn) {
        *self.shared.scaled.borrow_mut() = Some(f);
    }

    pub fn show(&self) {
        // SAFETY: the window exists as long as self.
        unsafe {
            if IsIconic(self.hwnd) != 0 {
                ShowWindow(self.hwnd, SW_RESTORE);
            }
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
        }
    }
}

impl Drop for EditorWindow {
    fn drop(&mut self) {
        // SAFETY: after clearing the pointer the window procedure ignores us.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
        }
    }
}

/// Makes the inside of an editor window exactly `w` x `h` pixels.
pub fn set_client_size(hwnd: HWND, w: i32, h: i32) {
    let (w, h) = (w.clamp(16, 16_384), h.clamp(16, 16_384));
    // SAFETY: only called on the UI thread with a handle from EditorWindow; the
    // API calls themselves tolerate a dead handle.
    unsafe {
        let shared = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared).as_ref();
        let (dw, dh) = frame_size(hwnd);
        let before = shared.map(|s| s.own_resize.replace(true));
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            w + dw,
            h + dh,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        if let (Some(s), Some(b)) = (shared, before) {
            s.own_resize.set(b);
        }
    }
}

/// Width and height the title bar and borders add.
unsafe fn frame_size(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        AdjustWindowRectExForDpi(&mut r, style, 0, 0, GetDpiForWindow(hwnd).max(96));
    }
    (r.right - r.left, r.bottom - r.top)
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        // Hold a reference of our own: a callback may close the editor.
        Rc::increment_strong_count(ptr);
        let shared = Rc::from_raw(ptr);
        match msg {
            WM_CLOSE => {
                shared.closed.set(true);
                ShowWindow(hwnd, SW_HIDE);
                return 0;
            }
            WM_SETFOCUS => {
                let child = GetWindow(hwnd, GW_CHILD);
                if !child.is_null() {
                    SetFocus(child);
                }
                return 0;
            }
            WM_SIZING => {
                if let Some(fit) = shared.fit.borrow().as_ref() {
                    let r = &mut *(lp as *mut RECT);
                    let (dw, dh) = frame_size(hwnd);
                    let (w, h) = fit(r.right - r.left - dw, r.bottom - r.top - dh);
                    let edge = wp as u32;
                    if matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT) {
                        r.left = r.right - w - dw;
                    } else {
                        r.right = r.left + w + dw;
                    }
                    if matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
                        r.top = r.bottom - h - dh;
                    } else {
                        r.bottom = r.top + h + dh;
                    }
                    return 1;
                }
            }
            WM_SIZE if wp as u32 != SIZE_MINIMIZED && !shared.own_resize.get() => {
                if let Some(resized) = shared.resized.borrow().as_ref() {
                    resized((lp & 0xFFFF) as i32, (lp >> 16 & 0xFFFF) as i32);
                }
            }
            WM_DPICHANGED => {
                if let Some(scaled) = shared.scaled.borrow().as_ref() {
                    scaled((wp & 0xFFFF) as f32 / 96.0);
                }
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
