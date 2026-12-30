//! Installs, removes and inspects SimpleEQ's audio module.
//!
//! Reading (`devices`, `module_installed`) works for everyone. Everything else
//! needs administrator rights and changes nothing if it fails half way.

mod com;
mod files;
mod listen;
mod plan;
mod player;
pub use plan::OTHER_EQUALIZER;
pub use player::Player;
mod registry;
mod service;
mod winreg;

use com::{Com, Object, create_enumerator, method, take_string};
use plan::Stage;
use registry::{Registry, Result, Tx};
use simpleeq_core::bus::Kind;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, IsUserAnAdmin, SHGetKnownFolderPath};
use winreg::WinRegistry;

pub use listen::{Listener, State};
pub use service::restart_audio;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// Endpoint GUID with braces, as `install` expects it.
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub adapter: String,
    pub is_default: bool,
    /// Plugged in and enabled.
    pub active: bool,
    pub installed: bool,
    /// Another equalizer or vendor effect on the same device.
    pub other_effect: Option<String>,
}

impl Device {
    /// "EarPods" says more than "Headset Earphone", but a card with several outputs needs both.
    pub fn name_for_people(&self) -> String {
        const PLAIN: [&str; 6] =
            ["headphones", "headset", "headset earphone", "headset microphone", "microphone", "мікрофон"];
        let plain = PLAIN.contains(&self.name.to_lowercase().as_str());
        if plain && !self.adapter.is_empty() { self.adapter.clone() } else { self.full_name() }
    }

    /// "Speakers (Some Card)", as Windows shows it.
    pub fn full_name(&self) -> String {
        if self.adapter.is_empty() { self.name.clone() } else { format!("{} ({})", self.name, self.adapter) }
    }
}

/// Whether a stream with this name on the bus, where long names are cut, runs on that device.
pub fn same_device(full_name: &str, on_bus: &str) -> bool {
    !on_bus.is_empty() && full_name.starts_with(on_bus)
}

/// Outputs, then microphones. In each group the default first, then active ones, then by name.
/// Devices that are gone for good are left out unless SimpleEQ is still on them.
pub fn devices() -> Result<Vec<Device>> {
    list_devices(&WinRegistry::machine(), Kind::ALL.map(default_device))
}

fn list_devices(reg: &dyn Registry, defaults: [Option<String>; 2]) -> Result<Vec<Device>> {
    const NAME: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},2";
    const ADAPTER: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6";
    const ACTIVE: u32 = 1;
    const NOT_PRESENT: u32 = 4;
    let mut out = Vec::new();
    let mut all = Vec::new();
    for (kind, root) in [(Kind::Output, plan::RENDER), (Kind::Input, plan::CAPTURE)] {
        all.extend(reg.subkeys(root)?.into_iter().map(|id| (kind, root, id)));
    }
    for (kind, root, id) in all {
        let key = format!(r"{root}\{id}");
        let state = reg.read(&key, "DeviceState")?.and_then(|v| v.as_dword()).unwrap_or(NOT_PRESENT) & 0xF;
        let installed = plan::is_installed_on(reg, &id)?;
        if state == NOT_PRESENT && !installed {
            continue;
        }
        let props = format!(r"{key}\Properties");
        let text = |name| -> Result<String> {
            Ok(reg.read(&props, name)?.and_then(|v| v.strings().into_iter().next()).unwrap_or_default())
        };
        out.push(Device {
            name: text(NAME)?,
            adapter: text(ADAPTER)?,
            kind,
            is_default: defaults[kind.i()].as_ref().is_some_and(|d| d.eq_ignore_ascii_case(&id)),
            active: state == ACTIVE,
            installed,
            other_effect: plan::other_effect(reg, &id)?,
            id,
        });
    }
    out.sort_by_key(|d| (d.kind.i(), !d.is_default, !d.active, d.name.to_lowercase()));
    Ok(out)
}

const DEVICES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio";

/// Notices on a thread of its own when devices come and go or the default changes.
pub struct Watch(Arc<Mutex<Option<Vec<Device>>>>);

impl Watch {
    pub fn start() -> Self {
        let news = Arc::new(Mutex::new(None));
        let shared = Arc::downgrade(&news);
        std::thread::spawn(move || {
            let changes = winreg::Changes::below(DEVICES);
            let mut known = devices().ok();
            let mut waited = 0;
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let Some(news) = shared.upgrade() else { return };
                // Reading the whole list takes long, so only when Windows has noted something there,
                // which includes a new default, and once a minute to be sure.
                waited += 1;
                if !changes.any() && waited < 30 {
                    continue;
                }
                waited = 0;
                let now = devices().ok();
                if now.is_some() && now != known {
                    known.clone_from(&now);
                    *news.lock().unwrap() = now;
                }
            }
        });
        Self(news)
    }

    /// The list of devices, once after every change.
    pub fn news(&self) -> Option<Vec<Device>> {
        self.0.lock().unwrap().take()
    }
}

/// Endpoint GUID of the default device, if there is one.
fn default_device(kind: Kind) -> Option<String> {
    type GetDefault = unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32;
    type GetId = unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32;
    let _com = Com::init();
    let enumerator = create_enumerator().ok()?;
    // SAFETY: vtable slots from mmdeviceapi.h: IMMDeviceEnumerator::GetDefaultAudioEndpoint
    // is number 4 and IMMDevice::GetId number 5, counting from QueryInterface as 0.
    unsafe {
        let mut device = null_mut();
        // eRender = 0, eCapture = 1; eConsole = 0
        if method::<GetDefault>(enumerator.0, 4)(enumerator.0, kind as i32, 0, &mut device) < 0 {
            return None;
        }
        let device = Object(device);
        let mut text = null_mut();
        if method::<GetId>(device.0, 5)(device.0, &mut text) < 0 {
            return None;
        }
        // "{0.0.0.00000000}.{guid}"
        take_string(text).rsplit_once('.').map(|p| p.1.to_string())
    }
}

/// Whether the installed module is exactly this one. False when nothing is installed.
pub fn module_matches(module: &[u8]) -> bool {
    let installed = install_dir().and_then(|d| std::fs::read(d.join(files::DLL)).map_err(|e| e.to_string()));
    installed.is_ok_and(|now| now == module)
}
pub fn module_installed() -> bool {
    let key = format!(r"{}\{}\InprocServer32", plan::CLASSES, plan::CLSID);
    let path = WinRegistry::machine().read(&key, "").ok().flatten().and_then(|v| v.strings().into_iter().next());
    path.is_some_and(|p| Path::new(&p).is_file())
}

/// Asked from Windows, not from the environment: a user can change the
/// environment that an elevated process gets.
fn install_dir() -> Result<PathBuf> {
    let mut p = null_mut();
    // SAFETY: valid id and out pointer; the string is freed by `take_string`.
    unsafe {
        if SHGetKnownFolderPath(&FOLDERID_ProgramFiles, 0, null_mut(), &mut p) < 0 {
            return Err("Cannot find the Program Files folder".into());
        }
        Ok(PathBuf::from(take_string(p)).join("SimpleEQ"))
    }
}

fn need_admin() -> Result<()> {
    // SAFETY: no arguments.
    if unsafe { IsUserAnAdmin() } == 0 {
        return Err("Administrator rights are needed".into());
    }
    Ok(())
}

fn check_ids(reg: &dyn Registry, ids: &[String]) -> Result<()> {
    for id in ids {
        let shape = id.len() == 38
            && id.starts_with('{')
            && id.ends_with('}')
            && id[1..37].chars().all(|c| c.is_ascii_hexdigit() || c == '-');
        if !shape || !(plan::is_input(reg, id)? || reg.key_exists(&format!(r"{}\{id}", plan::RENDER))?) {
            return Err(format!("Unknown audio device: {id}"));
        }
    }
    Ok(())
}

/// Writes the DLL to Program Files, registers it and adds it to the devices.
/// Taking bytes, not a path, leaves no moment in which somebody could swap the file.
/// Takes effect after `restart_audio`.
pub fn install(module: &[u8], device_ids: &[String]) -> Result<()> {
    need_admin()?;
    install_with(&mut WinRegistry::machine(), &install_dir()?, module, device_ids)
}

fn install_with(reg: &mut dyn Registry, dir: &Path, module: &[u8], ids: &[String]) -> Result<()> {
    check_ids(reg, ids)?;
    let copied = files::write_dll(module, dir)?;
    let target = copied.target().to_string_lossy().into_owned();
    let done = Tx::run(reg, |tx| {
        plan::install_module(tx, &target)?;
        ids.iter().try_for_each(|id| plan::install_device(tx, id, Stage::Endpoint))
    });
    match done {
        Ok(()) => copied.keep(),
        Err(_) => copied.revert(),
    }
    done
}

/// Makes sure Windows really runs SimpleEQ on these devices, after `restart_audio`.
/// Where it does not, tries the other places an effect can have, and if none works
/// puts the device back as it was and reports it.
pub fn settle(device_ids: &[String]) -> Result<()> {
    need_admin()?;
    let mut reg = WinRegistry::machine();
    let mut waiting: Vec<Device> = devices()?.into_iter().filter(|d| d.active && device_ids.contains(&d.id)).collect();
    for next in [Some(Stage::Mode), Some(Stage::Stream), None] {
        waiting.retain(|d| listen::is_heard(&d.id, d.kind, &format!("{} ({})", d.name, d.adapter)) == Some(false));
        if waiting.is_empty() {
            return Ok(());
        }
        Tx::run(&mut reg, |tx| {
            waiting.iter().try_for_each(|d| {
                plan::uninstall_device(tx, &d.id)?;
                next.map_or(Ok(()), |stage| plan::install_device(tx, &d.id, stage))
            })
        })?;
        restart_audio()?;
    }
    let names: Vec<&str> = waiting.iter().map(|d| d.name.as_str()).collect();
    Err(format!("Windows does not let SimpleEQ work on: {}. It is back as it was.", names.join(", ")))
}

/// Takes SimpleEQ off these devices and puts their previous values back.
pub fn uninstall(device_ids: &[String]) -> Result<()> {
    need_admin()?;
    let mut reg = WinRegistry::machine();
    check_ids(&reg, device_ids)?;
    Tx::run(&mut reg, |tx| device_ids.iter().try_for_each(|id| plan::uninstall_device(tx, id)))
}

/// Removes the module and every trace of it. User settings stay.
pub fn uninstall_all() -> Result<()> {
    need_admin()?;
    let dir = install_dir()?;
    Tx::run(&mut WinRegistry::machine(), plan::uninstall_everything)?;
    files::remove_dll(&dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use registry::{Value, fake::Fake};

    const A: &str = "{11111111-2222-3333-4444-555555555555}";

    fn guid_text(g: &windows_sys::core::GUID) -> String {
        let d = g.data4;
        format!(
            "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
            g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
        )
    }

    #[test]
    fn class_id_matches_the_module() {
        assert_eq!(guid_text(&simpleeq_apo::CLSID_SIMPLEEQ), plan::CLSID);
    }

    #[test]
    fn a_failed_install_leaves_no_file_and_no_keys() {
        let root = std::env::temp_dir().join(format!("simpleeq-setup-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (dll, dir) = (b"MZ", root.join("SimpleEQ"));
        let mut reg = Fake::default();
        reg.set(&format!(r"{}\{A}", plan::RENDER), "DeviceState", Value::dword(1));
        for key in [plan::AUDIO, plan::CLASSES, plan::APOS] {
            reg.set(key, "x", Value::dword(1));
        }
        let before = reg.clone();

        let ids = [A.to_string()];
        reg.fail_after = Some(20);
        assert!(install_with(&mut reg, &dir, dll, &ids).is_err());
        assert_eq!(reg, before);
        assert!(!dir.exists());

        for bad in ["", "{x}", r"..\..\..\..\..\..\Policies\aaaaaaaaaaaa", "{00000000-0000-0000-0000-000000000000}"] {
            assert!(install_with(&mut reg, &dir, dll, &[bad.to_string()]).is_err());
        }
        assert_eq!(reg, before);

        install_with(&mut reg, &dir, dll, &ids).unwrap();
        assert!(list_devices(&reg, [None, None]).unwrap()[0].installed);
        Tx::run(&mut reg, plan::uninstall_everything).unwrap();
        files::remove_dll(&dir);
        assert_eq!(reg, before);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn devices_are_filtered_and_sorted() {
        let mut reg = Fake::default();
        for (i, (state, name)) in [(1, "b"), (4, "gone"), (8, "a"), (1, "c")].into_iter().enumerate() {
            let key = format!(r"{}\{{{i}}}", plan::RENDER);
            reg.set(&key, "DeviceState", Value::dword(0x2000_0000 | state));
            let props = format!(r"{key}\Properties");
            reg.set(&props, "{a45c254e-df1c-4efd-8020-67d146a850e0},2", Value::sz(name));
        }
        reg.set(&format!(r"{}\{{9}}", plan::CAPTURE), "DeviceState", Value::dword(1));
        let list = list_devices(&reg, [Some("{3}".into()), None]).unwrap();
        assert_eq!(list.last().map(|d| d.kind), Some(Kind::Input));
        let list = &list[..3];
        let names: Vec<&str> = list.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["c", "b", "a"]);
        assert!(list[0].is_default && !list[2].active);
    }

    /// Reads this computer; changes nothing.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn device_list_cost() {
        let start = std::time::Instant::now();
        (0..50).for_each(|_| drop(devices().unwrap()));
        println!("COST list of devices {:.2} ms", start.elapsed().as_secs_f64() * 20.0);
        let changes = winreg::Changes::below(DEVICES);
        let start = std::time::Instant::now();
        (0..50).for_each(|_| _ = changes.any());
        println!("COST nothing new {:.2} ms", start.elapsed().as_secs_f64() * 20.0);
    }

    #[test]
    #[ignore = "prints the real devices"]
    fn real_devices() {
        for d in devices().unwrap() {
            println!("{d:?}");
        }
        println!("module installed: {}", module_installed());
        println!("install without admin: {:?}", need_admin());
        println!("folder: {:?}", install_dir());
    }

    /// Opens the default microphone for a moment. Nothing is recorded or changed.
    #[test]
    #[ignore = "uses the real microphone"]
    fn real_microphone() {
        for d in devices().unwrap().iter().filter(|d| d.is_default) {
            let listener = Listener::new(&d.id, d.kind);
            std::thread::sleep(std::time::Duration::from_millis(1200));
            println!("{:?} {} ({}): {:?}, other: {:?}", d.kind, d.name, d.adapter, listener.state(), d.other_effect);
            assert_eq!(listener.state(), State::Running);
        }
    }
}
