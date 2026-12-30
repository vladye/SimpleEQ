//! Connecting SimpleEQ to output devices. The change itself needs administrator
//! rights, so the app starts itself once more, elevated, for just that step.

use crate::audio::wide;
use crate::i18n::t;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver, channel};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

fn error_file() -> PathBuf {
    // Only administrators can write here, everybody can read.
    let base = std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".into());
    PathBuf::from(base).join("SimpleEQ").join("setup-error.txt")
}

/// `simpleeq --setup change +<id to add> -<id to remove> ...` or `--setup uninstall-all`.
pub fn elevated_main(action: &str, ids: &[String]) -> i32 {
    let _ = std::fs::remove_file(error_file());
    let with =
        |sign: char| -> Vec<String> { ids.iter().filter_map(|i| i.strip_prefix(sign)).map(Into::into).collect() };
    let (add, remove) = (with('+'), with('-'));
    let result = match action {
        "change" => change(&add, &remove),
        "uninstall-all" => simpleeq_setup::uninstall_all().and_then(|()| simpleeq_setup::restart_audio()),
        _ => Err(format!("unknown action {action}")),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            if let Some(dir) = error_file().parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(error_file(), e);
            1
        }
    }
}

fn change(add: &[String], remove: &[String]) -> Result<(), String> {
    if !remove.is_empty() {
        simpleeq_setup::uninstall(remove)?;
    }
    if !add.is_empty() {
        simpleeq_setup::install(&module()?, add)?;
    }
    simpleeq_setup::restart_audio()?;
    simpleeq_setup::settle(add)
}

include!(concat!(env!("OUT_DIR"), "/module.rs"));

/// The audio module that belongs to this version of the app. Released programs carry it
/// inside; a development build looks for it next to itself.
pub fn module() -> Result<Cow<'static, [u8]>, String> {
    if let Some(bytes) = MODULE {
        return Ok(Cow::Borrowed(bytes));
    }
    let file = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("simpleeq_apo.dll");
    std::fs::read(&file).map(Cow::Owned).map_err(|e| format!("{}: {e}", file.display()))
}

/// Applies the choice in the background. Windows asks for permission once.
/// With `last` no device is left, so the module is removed from the system too.
pub fn apply(add: Vec<String>, remove: Vec<String>, last: bool) -> Receiver<Result<(), String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let ids: Vec<String> =
            add.iter().map(|i| format!("+{i}")).chain(remove.iter().map(|i| format!("-{i}"))).collect();
        let _ = tx.send(if last { run_elevated("uninstall-all", &[]) } else { run_elevated("change", &ids) });
    });
    rx
}
fn run_elevated(action: &str, ids: &[String]) -> Result<(), String> {
    // Ids are endpoint GUIDs; anything else has no business on a command line.
    let safe = |id: &String| id.chars().all(|c| c.is_ascii_alphanumeric() || "{}-+".contains(c));
    if !ids.iter().all(safe) {
        return Err(t(
            "Незрозумілий ідентифікатор пристрою",
            "Unexpected device id",
            "Непонятный идентификатор устройства",
        )
        .into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (verb, file) = (wide("runas"), wide(&exe.to_string_lossy()));
    let params = wide(&format!("--setup {action} {}", ids.join(" ")));
    // SAFETY: the structure and strings live until the call returns; the handle is closed once.
    let code = unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: verb.as_ptr(),
            lpFile: file.as_ptr(),
            lpParameters: params.as_ptr(),
            nShow: SW_HIDE,
            ..std::mem::zeroed()
        };
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            return Err(t(
                "Без дозволу адміністратора нічого не змінено",
                "Nothing changed: permission was not given",
                "Без разрешения администратора ничего не изменено",
            )
            .into());
        }
        let mut code = 1;
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        code
    };
    if code == 0 {
        return Ok(());
    }
    Err(std::fs::read_to_string(error_file()).unwrap_or_else(|_| {
        t(
            "Не вдалося змінити налаштування звуку",
            "Could not change the sound settings",
            "Не удалось изменить настройки звука",
        )
        .into()
    }))
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Whether SimpleEQ starts with Windows, hidden in the tray.
pub fn autostart() -> bool {
    let (key, name) = (wide(RUN_KEY), wide("SimpleEQ"));
    // SAFETY: valid strings; only the existence of the value is asked for.
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), null_mut())
            == 0
    }
}

/// What Windows starts, when it starts SimpleEQ.
fn command_for(exe: &Path) -> String {
    format!("\"{}\" --tray", exe.display())
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    write_autostart(on.then_some(&exe))
}

fn write_autostart(exe: Option<&Path>) -> Result<(), String> {
    let (key, name) = (wide(RUN_KEY), wide("SimpleEQ"));
    let command = exe.map(|e| wide(&command_for(e)));
    // SAFETY: valid strings, and the size covers exactly the command with its terminator.
    let code = unsafe {
        if let Some(command) = &command {
            let bytes = (command.len() * 2) as u32;
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, command.as_ptr().cast(), bytes)
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr())
        }
    };
    if code == 0 { Ok(()) } else { Err(std::io::Error::from_raw_os_error(code as i32).to_string()) }
}

const HOME_PAGE: &str = "https://github.com/vladye/SimpleEQ";
const DOWNLOAD_PAGE: &str = "https://github.com/vladye/SimpleEQ/releases/latest";

/// Opens SimpleEQ's page in the user's browser.
pub fn open_home_page() {
    open(HOME_PAGE);
}

pub fn open_download_page() {
    open(DOWNLOAD_PAGE);
}

fn open(page: &'static str) {
    if cfg!(test) {
        return;
    }
    let (verb, page) = (wide("open"), wide(page));
    // SAFETY: valid strings; the address is one of the two above.
    unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), page.as_ptr(), null(), null(), SW_SHOWNORMAL) };
}
