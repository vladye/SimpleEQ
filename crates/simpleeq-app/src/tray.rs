//! Tray icon. SimpleEQ lives here while its window is closed.

use crate::audio::wide;
use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NONE, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Open,
    ToggleSound,
    ToggleMicrophone,
    Quit,
}

/// Menu line: what it does, its text, and a tick for things that can be on or off.
pub type Item = (Action, &'static str, bool);

thread_local! {
    static ACTION: Cell<Option<Action>> = const { Cell::new(None) };
    static MENU: RefCell<Vec<Item>> = const { RefCell::new(Vec::new()) };
    /// Explorer has restarted and forgotten all tray icons.
    static LOST: Cell<bool> = const { Cell::new(false) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

/// Must be created and dropped on the main thread, whose message loop it uses.
pub struct Tray {
    data: NOTIFYICONDATAW,
}

fn put(to: &mut [u16], text: &str) {
    let room = to.len() - 1;
    to.fill(0);
    to.iter_mut().zip(text.encode_utf16().take(room)).for_each(|(d, s)| *d = s);
}

impl Tray {
    pub fn show(icon: HICON) -> Option<Self> {
        // SAFETY: ordinary window creation with valid strings; failures are checked.
        unsafe {
            let class = wide("SimpleEQTray");
            let instance = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc); // fails harmlessly when it already exists
            TASKBAR_CREATED.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let mut data = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: WM_TRAY,
                hIcon: if icon.is_null() { LoadIconW(null_mut(), IDI_APPLICATION) } else { icon },
                ..std::mem::zeroed()
            };
            put(&mut data.szTip, "SimpleEQ");
            if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
                DestroyWindow(hwnd);
                return None;
            }
            LOST.set(false);
            Some(Self { data })
        }
    }

    pub fn is_lost(&self) -> bool {
        LOST.get()
    }

    pub fn set_menu(items: Vec<Item>) {
        MENU.set(items);
    }

    pub fn take_action() -> Option<Action> {
        ACTION.take()
    }

    pub fn notify(&self, title: &str, text: &str) {
        let mut d = self.data;
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_NONE;
        put(&mut d.szInfoTitle, title);
        put(&mut d.szInfo, text);
        // SAFETY: the icon exists for as long as self.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: created in `show` on this thread.
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.data);
            DestroyWindow(self.data.hWnd);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg != WM_TRAY {
        if msg != 0 && msg == TASKBAR_CREATED.get() {
            LOST.set(true);
        }
        // SAFETY: arguments come straight from Windows.
        return unsafe { DefWindowProcW(hwnd, msg, w, l) };
    }
    match l as u32 {
        WM_LBUTTONUP => ACTION.set(Some(Action::Open)),
        WM_RBUTTONUP => {
            let items = MENU.with_borrow(Clone::clone);
            // SAFETY: menu is created and destroyed here; the window belongs to this thread.
            let id = unsafe {
                let menu = CreatePopupMenu();
                for (i, (action, text, tick)) in items.iter().enumerate() {
                    if *action == Action::Quit {
                        AppendMenuW(menu, MF_SEPARATOR, 0, null());
                    }
                    let flags = MF_STRING | if *tick { MF_CHECKED } else { MF_UNCHECKED };
                    AppendMenuW(menu, flags, i + 1, wide(text).as_ptr());
                }
                SetMenuDefaultItem(menu, 1, 0);
                let mut at = POINT { x: 0, y: 0 };
                GetCursorPos(&mut at);
                SetForegroundWindow(hwnd); // otherwise the menu does not close by itself
                let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, 0, hwnd, null());
                DestroyMenu(menu);
                id
            };
            if let Some(item) = usize::try_from(id - 1).ok().and_then(|i| items.get(i)) {
                ACTION.set(Some(item.0));
            }
        }
        _ => {}
    }
    0
}
