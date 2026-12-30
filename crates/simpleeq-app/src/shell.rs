//! What SimpleEQ asks of Windows for its window: the tray, hiding, and whether anybody can see it.
//! Works on the bare window handle, whatever draws inside it.
//!
//! Most of these calls send window messages at once, so they must not be made while the user
//! interface is borrowed. The main loop is the right place.

use crate::audio::wide;
use crate::i18n::t;
use crate::tray::{Action, Tray};
use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Class of the windows GPUI makes. Without it a folder window called "SimpleEQ" would match.
const CLASS: &str = "Zed::Window";

thread_local! {
    static HIDE: Cell<bool> = const { Cell::new(false) };
    static QUIT: Cell<bool> = const { Cell::new(false) };
}

/// While it lives, timers are exact to 1 ms. Costs power, so only while something moves.
pub struct FineClock;

impl FineClock {
    pub fn start() -> Self {
        // SAFETY: paired with the call in `drop`.
        unsafe { timeBeginPeriod(1) };
        Self
    }
}

impl Drop for FineClock {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { timeEndPeriod(1) };
    }
}

pub struct Shell {
    hwnd: HWND,
    icon: HICON,
    use_tray: bool,
    tray: Option<Tray>,
    /// The balloon that explains the tray has been shown.
    hinted: bool,
    covered: bool,
    looked_at: Instant,
    /// Beside the screen, for taking pictures while somebody works.
    away: bool,
}

/// Another SimpleEQ asks this one to make room for it.
fn quit_message() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    // SAFETY: a valid string.
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(wide("SimpleEQ.MakeRoom").as_ptr()) })
}

impl Shell {
    /// `quiet`: started in the tray, so nobody needs to be told where SimpleEQ is.
    pub fn new(hwnd: isize, use_tray: bool, quiet: bool) -> Self {
        let icon = make_icon(32);
        // SAFETY: calls for our own window on its thread; the procedure removes itself at the end.
        unsafe {
            SendMessageW(hwnd as _, WM_SETICON, ICON_SMALL as usize, icon as isize);
            SendMessageW(hwnd as _, WM_SETICON, ICON_BIG as usize, make_icon(64) as isize);
            SetWindowSubclass(hwnd as _, Some(window_proc), 1, 0);
        }
        Self {
            hwnd: hwnd as _,
            icon,
            use_tray,
            tray: None,
            hinted: quiet,
            covered: false,
            looked_at: Instant::now(),
            away: false,
        }
    }

    /// Moves the still hidden window off the screen and out of the taskbar. It draws all the same.
    pub fn go_away(&mut self) {
        self.away = true;
        let how = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE;
        // SAFETY: our own window.
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) & !(WS_EX_APPWINDOW as isize);
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize);
            SetWindowPos(self.hwnd, null_mut(), -20_000, 0, 0, 0, how);
        }
    }

    /// Puts the still hidden window into the middle of the screen, with this size inside.
    pub fn place(&self, width: f32, height: f32) {
        // SAFETY: our own window; the structs are filled by Windows.
        unsafe {
            let dpi = GetDpiForWindow(self.hwnd) as f32 / 96.0;
            let mut m: MONITORINFO = std::mem::zeroed();
            m.cbSize = size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY), &mut m);
            let (mut client, mut outer): (RECT, RECT) = std::mem::zeroed();
            GetClientRect(self.hwnd, &mut client);
            GetWindowRect(self.hwnd, &mut outer);
            let work = m.rcWork;
            let w = (width * dpi) as i32 + (outer.right - outer.left) - client.right;
            let h = (height * dpi) as i32 + (outer.bottom - outer.top) - client.bottom;
            let (w, h) = (w.min(work.right - work.left), h.min(work.bottom - work.top));
            let (x, y) = ((work.left + work.right - w) / 2, (work.top + work.bottom - h) / 2);
            SetWindowPos(self.hwnd, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    /// Left, top, right and bottom on the screen.
    pub fn place_now(&self) -> [i32; 4] {
        // SAFETY: a valid out pointer.
        let r = unsafe {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(self.hwnd, &mut r);
            r
        };
        [r.left, r.top, r.right, r.bottom]
    }

    pub fn place_at(&self, [left, top, right, bottom]: [i32; 4]) {
        let how = SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: our own window.
        unsafe { SetWindowPos(self.hwnd, null_mut(), left, top, right - left, bottom - top, how) };
    }

    /// The edge of the window belongs to Windows 11, but takes the colours of the theme.
    pub fn color_frame(&self, caption: [u8; 3], border: [u8; 3], text: [u8; 3], light: bool) {
        Self::color(self.hwnd, caption, border, text, light);
    }

    fn color(hwnd: HWND, caption: [u8; 3], border: [u8; 3], text: [u8; 3], light: bool) {
        let c = |[r, g, b]: [u8; 3]| r as u32 | (g as u32) << 8 | (b as u32) << 16;
        const DARK: u32 = 20;
        const BORDER: u32 = 34;
        const CAPTION: u32 = 35;
        const TEXT: u32 = 36;
        for (what, value) in [(DARK, !light as u32), (BORDER, c(border)), (CAPTION, c(caption)), (TEXT, c(text))] {
            // SAFETY: valid window, each of these takes 4 bytes. Older Windows just says no.
            unsafe { DwmSetWindowAttribute(hwnd, what, (&raw const value).cast(), 4) };
        }
    }

    /// Open and not minimized, whether or not something covers it.
    pub fn is_open(&self) -> bool {
        // SAFETY: a wrong handle only gives false.
        unsafe { IsWindowVisible(self.hwnd) != 0 && IsIconic(self.hwnd) == 0 }
    }

    /// Hides the window soon, from wherever it was closed.
    pub fn ask_to_hide() {
        HIDE.set(true);
    }

    pub fn asked_to_quit(&self) -> bool {
        QUIT.get()
    }

    /// Does what `ask_to_hide` wanted. Without a tray, closing ends the program.
    pub fn obey(&mut self) {
        if HIDE.take() {
            if self.tray.is_some() { self.hide() } else { QUIT.set(true) }
        }
    }

    pub fn show(&self, focus: bool) {
        // SAFETY: our own window, called on its thread.
        unsafe {
            if IsIconic(self.hwnd) != 0 {
                ShowWindow(self.hwnd, SW_RESTORE);
            }
            ShowWindow(self.hwnd, if focus { SW_SHOW } else { SW_SHOWNOACTIVATE });
            if focus {
                SetForegroundWindow(self.hwnd);
            }
        }
    }

    /// Takes the window and the tray icon away before the plugins are stopped.
    pub fn leave(&mut self) {
        // SAFETY: as above.
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.tray = None;
    }

    fn hide(&mut self) {
        // SAFETY: as above.
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        if let (false, Some(tray)) = (self.hinted, &self.tray) {
            self.hinted = true;
            tray.notify(
                t("SimpleEQ працює в треї", "SimpleEQ is in the tray", "SimpleEQ работает в трее"),
                t(
                    "Звук обробляється далі. Щоб вимкнути, натисни на іконку правою кнопкою і вибери «Вийти».",
                    "Your sound is still processed. To stop, right-click the icon and choose Quit.",
                    "Звук обрабатывается дальше. Чтобы выключить, нажми на иконку правой кнопкой и выбери «Выйти».",
                ),
            );
        }
    }

    /// The user holds the left button, so an edit is probably not finished.
    pub fn button_is_down() -> bool {
        // SAFETY: no pointers involved.
        unsafe { GetAsyncKeyState(VK_LBUTTON as i32) < 0 }
    }

    /// Whether other windows, a full-screen game for example, hide all of SimpleEQ.
    pub fn is_covered(&mut self) -> bool {
        if self.away {
            return false;
        }
        // Asking takes a while, and a quarter of a second makes no difference here.
        if self.looked_at.elapsed() > Duration::from_millis(250) {
            self.looked_at = Instant::now();
            self.covered = self.look_if_covered();
        }
        self.covered
    }

    fn look_if_covered(&self) -> bool {
        // SAFETY: valid out pointer; the calls only look things up.
        unsafe {
            let mut r = std::mem::zeroed();
            if GetWindowRect(self.hwnd, &mut r) == 0 {
                return false;
            }
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            // A grid of points: one free spot is enough to keep drawing.
            !(1..6).flat_map(|x| (1..6).map(move |y| (x, y))).any(|(x, y)| {
                let at = POINT { x: r.left + w * x / 6, y: r.top + h * y / 6 };
                GetAncestor(WindowFromPoint(at), GA_ROOT) == self.hwnd
            })
        }
    }

    /// Keeps the tray icon and its menu up to date, and tells what was chosen there.
    pub fn serve_tray(&mut self, input: bool, output: bool) -> Option<Action> {
        if !self.use_tray {
            return None;
        }
        if self.tray.as_ref().is_some_and(Tray::is_lost) {
            self.tray = None;
        }
        if self.tray.is_none() {
            self.tray = Tray::show(self.icon);
        }
        Tray::set_menu(vec![
            (Action::Open, t("Відкрити SimpleEQ", "Open SimpleEQ", "Открыть SimpleEQ"), false),
            (Action::ToggleMicrophone, t("Обробляти вхід", "Process input", "Обрабатывать вход"), input),
            (Action::ToggleSound, t("Обробляти вихід", "Process output", "Обрабатывать выход"), output),
            (
                Action::Quit,
                t("Вийти і вимкнути обробку", "Quit and stop processing", "Выйти и выключить обработку"),
                false,
            ),
        ]);
        Tray::take_action()
    }
}

/// Minimizing goes to the tray like closing does.
unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _id: usize, _data: usize) -> LRESULT {
    match msg {
        // GPUI would destroy the window when it is busy at this moment and cannot be asked.
        WM_CLOSE => {
            HIDE.set(true);
            return 0;
        }
        WM_SYSCOMMAND if (w & 0xFFF0) as u32 == SC_MINIMIZE => {
            HIDE.set(true);
            return 0;
        }
        // GPUI minimizes by itself when the button in its title bar is released.
        WM_NCLBUTTONUP if w as u32 == HTMINBUTTON => {
            HIDE.set(true);
            return 0;
        }
        // A copy that is checked off screen is in nobody's way, and stopping it would spoil the check.
        _ if msg != 0 && msg == quit_message() && std::env::var_os("SIMPLEEQ_DEMO_AWAY").is_none() => {
            QUIT.set(true);
            return 0;
        }
        _ => {}
    }
    // SAFETY: arguments come straight from Windows.
    unsafe {
        if msg == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(window_proc), 1);
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

/// File of the program that owns a window.
fn program_of(hwnd: HWND) -> Option<String> {
    // SAFETY: valid out pointers; the handle is closed again.
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(hwnd, &mut id);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return None;
        }
        let mut name = [0u16; 1024];
        let mut n = name.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut n) != 0;
        CloseHandle(process);
        ok.then(|| String::from_utf16_lossy(&name[..n as usize]))
    }
}

/// False when SimpleEQ already runs; its window is brought to the front then. A SimpleEQ from another
/// file, an older version for example, is asked to end and makes room for this one.
pub fn first_instance() -> bool {
    let mine = std::env::current_exe().map(|p| p.display().to_string().to_lowercase()).unwrap_or_default();
    let start = Instant::now();
    loop {
        // SAFETY: valid strings; the last mutex is deliberately kept until the process ends.
        unsafe {
            let mutex = CreateMutexW(std::ptr::null(), 0, wide("Local\\SimpleEQ.App").as_ptr());
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return true;
            }
            CloseHandle(mutex);
            let hwnd = FindWindowW(wide(CLASS).as_ptr(), wide(crate::TITLE).as_ptr());
            if hwnd.is_null() {
                // It is starting or ending just now.
                if start.elapsed() > Duration::from_secs(3) {
                    return false;
                }
            } else {
                let other = program_of(hwnd).is_some_and(|p| p.to_lowercase() != mine);
                if !other || start.elapsed() > Duration::from_secs(8) {
                    ShowWindow(hwnd, SW_SHOW);
                    SetForegroundWindow(hwnd);
                    return false;
                }
                PostMessageW(hwnd, quit_message(), 0, 0);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The icon of the program in one size, drawn in code.
fn make_icon(n: u32) -> HICON {
    let picture = crate::icon_dib(n);
    // SAFETY: a complete picture in the form of an icon resource; a failure gives null.
    unsafe {
        CreateIconFromResourceEx(
            picture.as_ptr(),
            picture.len() as u32,
            1,
            0x0003_0000, // the only version there is
            n as i32,
            n as i32,
            LR_DEFAULTCOLOR,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_accepts_the_icon() {
        for n in [16, 32, 64] {
            let icon = make_icon(n);
            assert!(!icon.is_null());
            // SAFETY: made just now.
            unsafe { DestroyIcon(icon) };
        }
    }
}
