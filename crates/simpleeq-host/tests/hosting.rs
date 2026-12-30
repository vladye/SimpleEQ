//! Loads the real test plugins from `simpleeq-testplugs` and uses them like the app does.

use simpleeq_core::model::PluginFormat;
use simpleeq_host::*;
use simpleeq_testplugs as tp;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::BOOL;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Cargo does not say where it puts the DLL of a dependency, so ask it.
fn test_dll() -> &'static Path {
    static DLL: OnceLock<PathBuf> = OnceLock::new();
    DLL.get_or_init(|| {
        let args = ["build", "--offline", "-p", "simpleeq-testplugs", "--message-format=json"];
        let out = Command::new(env!("CARGO")).args(args).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let path = text.split('"').find(|s| s.ends_with("simpleeq_testplugs.dll"));
        path.expect("simpleeq-testplugs did not build").replace("\\\\", "\\").into()
    })
}

/// A private folder with a VST2 dll, a VST3 file and a VST3 bundle.
fn plugins(test: &str) -> Dir {
    let dll = test_dll();

    let dir = std::env::temp_dir().join(format!("simpleeq-host-{}-{test}", std::process::id()));
    let bundle = dir.join("deep/Bundle.vst3/Contents/x86_64-win");
    std::fs::create_dir_all(&bundle).unwrap();
    for to in [dir.join("two.dll"), dir.join("three.vst3"), bundle.join("Bundle.vst3")] {
        std::fs::copy(dll, to).unwrap();
    }
    Dir(dir)
}

/// Every flavour of plugin the host supports.
fn all(dir: &Dir) -> Vec<PluginInfo> {
    let mut list = probe(PluginFormat::Vst2, &dir.0.join("two.dll")).unwrap();
    list.extend(probe(PluginFormat::Vst3, &dir.0.join("three.vst3")).unwrap());
    assert_eq!(list.len(), 3);
    list
}

fn load(info: &PluginInfo, state: &[u8]) -> (Plugin, Processor) {
    Plugin::load(info, 48_000.0, 256, state).unwrap_or_else(|e| panic!("{}: {e}", info.name))
}

/// Gain the processor applies to the left and right channel.
fn gain(p: &mut Processor) -> f32 {
    let mut buf = [0.25, -0.5].repeat(64);
    p.process(&mut buf, 2);
    let g = buf[0] / 0.25;
    for f in buf.as_chunks::<2>().0 {
        assert!((f[0] - 0.25 * g).abs() < 1e-6 && (f[1] + 0.5 * g).abs() < 1e-6);
    }
    g
}

fn pump() {
    unsafe {
        let mut m: MSG = std::mem::zeroed();
        while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

/// The editor window of this thread's plugin and the plugin's own child in it.
fn windows() -> Option<(*mut c_void, *mut c_void)> {
    // Only this thread's windows: tests run side by side, and a walk through all windows
    // ends early when another test closes the one it has just reached.
    unsafe extern "system" fn check(window: HWND, found: LPARAM) -> BOOL {
        let mut name = [0u16; 64];
        // SAFETY: `found` points to the variable below, which outlives the call.
        unsafe {
            let n = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) as usize;
            if String::from_utf16_lossy(&name[..n]) == "SimpleEQPluginEditor" {
                *(found as *mut HWND) = window;
                return 0;
            }
        }
        1
    }
    let mut top: HWND = std::ptr::null_mut();
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), Some(check), &raw mut top as LPARAM);
        (!top.is_null()).then(|| (top as _, GetWindow(top, GW_CHILD) as _))
    }
}

fn send(msg: u32, wp: usize, lp: isize) {
    let (_, child) = windows().expect("editor");
    unsafe { SendMessageW(child as _, msg, wp, lp) };
}

fn client_size() -> (i32, i32) {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(windows().expect("editor").0 as _, &mut r) };
    (r.right, r.bottom)
}

#[test]
fn finds_and_probes() {
    let dir = plugins("probe");
    std::fs::write(dir.0.join("notes.txt"), "x").unwrap();
    std::fs::write(dir.0.join("fake.dll"), "MZ not really").unwrap();
    let found = find_files(&[dir.0.clone(), dir.0.join("deep"), dir.0.join("missing")]);
    let names: Vec<_> = found.iter().map(|(f, p)| (*f, p.file_name().unwrap().to_str().unwrap())).collect();
    let v3 = PluginFormat::Vst3;
    assert_eq!(names, [(v3, "Bundle.vst3"), (v3, "three.vst3"), (PluginFormat::Vst2, "two.dll")]);

    let two = &probe(PluginFormat::Vst2, &found[2].1).unwrap()[0];
    assert_eq!((two.name.as_str(), two.vendor.as_str(), two.class_id.as_str()), (tp::VST2_NAME, tp::VENDOR, ""));
    for path in [&found[0].1, &found[1].1] {
        let three = probe(v3, path).unwrap();
        assert_eq!(three.len(), 2);
        assert_eq!((three[0].name.as_str(), three[0].vendor.as_str()), (tp::VST3_NAME, tp::VENDOR));
        assert_eq!(three[0].class_id.len(), 32);
        assert!(!three[0].is_instrument && three[1].is_instrument);
    }
    default_folders().iter().for_each(|f| assert!(f.is_dir()));
}

#[test]
fn processes_any_shape_of_audio() {
    let dir = plugins("process");
    for info in all(&dir) {
        let (plugin, mut p) = load(&info, &[]);
        assert_eq!(plugin.info(), &info);
        assert_eq!(gain(&mut p), 1.0);
        for channels in [1usize, 2, 6, 8] {
            for frames in [0usize, 1, 255, 256, 257, 5_000] {
                let input: Vec<f32> = (0..frames * channels).map(|i| (i as f32 * 0.37).sin()).collect();
                let mut buf = input.clone();
                p.process(&mut buf, channels);
                assert_eq!(buf, input, "{} {channels}ch {frames}", info.name);
            }
        }
        p.process(&mut [], 0);
    }
}

#[test]
fn settings_and_latency_survive() {
    let dir = plugins("state");
    for info in all(&dir) {
        let state = {
            let (mut plugin, mut p) = load(&info, &[]);
            plugin.open_editor("Тест").unwrap();
            send(tp::SET_GAIN, 250, 0);
            assert_eq!(gain(&mut p), 0.5, "{}: the edit must reach the audio", info.name);
            plugin.idle();
            send(tp::SET_GAIN, 750, 0);
            // No audio in between: the saved settings must be up to date anyway.
            plugin.state()
        };
        let (plugin, mut p) = load(&info, &state);
        assert_eq!(gain(&mut p), 1.5, "{}", info.name);
        assert_eq!(plugin.state(), state);
        let latency = if info.format == PluginFormat::Vst2 { 7 } else { tp::LATENCY };
        // The single-object VST3 has nobody to send it the message.
        assert_eq!(plugin.latency_frames(), if info.is_instrument { 0 } else { latency });
    }
}

#[test]
fn restart_requests_are_served() {
    let dir = plugins("restart");
    for info in all(&dir).into_iter().filter(|i| !i.is_instrument) {
        let (mut plugin, mut p) = load(&info, &[]);
        plugin.open_editor("Restart").unwrap();
        send(tp::NEW_LATENCY, 99, 0);
        plugin.idle();
        assert_eq!(plugin.latency_frames(), 99, "{}", info.name);
        assert_eq!(gain(&mut p), 1.0);
    }
}

#[test]
fn editor_opens_resizes_and_closes() {
    let dir = plugins("editor");
    for info in all(&dir) {
        let (mut plugin, mut p) = load(&info, &[]);
        assert!(plugin.has_editor() && !plugin.editor_open() && windows().is_none());
        plugin.open_editor("SimpleEQ тест").unwrap();
        pump();
        assert!(plugin.editor_open());
        assert_eq!(client_size(), tp::EDITOR_SIZE, "{}", info.name);
        send(tp::RESIZE, 500, 333);
        assert_eq!(client_size(), (500, 333), "{}", info.name);
        plugin.open_editor("again").unwrap();

        // The X button closes only the editor.
        let (top, _) = windows().unwrap();
        unsafe { SendMessageW(top as _, WM_CLOSE, 0, 0) };
        assert!(!plugin.editor_open());
        plugin.idle();
        assert!(windows().is_none());
        assert_eq!(gain(&mut p), 1.0);

        plugin.open_editor("second time").unwrap();
        assert!(plugin.editor_open() && windows().is_some());
        plugin.close_editor();
        assert!(!plugin.editor_open() && windows().is_none());

        // Dropping the plugin with an open editor is fine too.
        plugin.open_editor("third time").unwrap();
        drop(plugin);
        assert!(windows().is_none());
        pump();
    }
}

#[test]
fn processor_outlives_the_plugin() {
    let dir = plugins("drop");
    for info in all(&dir) {
        for _ in 0..5 {
            let (mut plugin, mut p) = load(&info, &[]);
            plugin.open_editor("Drop").unwrap();
            send(tp::SET_GAIN, 1000, 0);
            assert_eq!(gain(&mut p), 2.0);
            let (tx, rx) = std::sync::mpsc::channel();
            let audio = std::thread::spawn(move || {
                let mut seen_dry = 0;
                while seen_dry < 1_000 {
                    match gain(&mut p) {
                        1.0 => seen_dry += 1,
                        g => assert_eq!(g, 2.0),
                    }
                    let _ = tx.send(());
                }
            });
            (0..50).for_each(|_| rx.recv().unwrap());
            drop(plugin);
            audio.join().unwrap();
        }
    }
}

#[test]
fn damaged_settings_never_reach_the_plugin() {
    let dir = plugins("garbage");
    let list = all(&dir);
    let states: Vec<_> = list.iter().map(|i| load(i, &[]).0.state()).collect();
    for (info, good) in list.iter().zip(&states) {
        let mut flipped = good.clone();
        *flipped.last_mut().unwrap() ^= 1;
        for bad in [&b"garbage"[..], &[0], &[0xFF; 5_000], &good[..good.len() - 1], &flipped] {
            assert!(Plugin::load(info, 48_000.0, 256, bad).is_err(), "{}", info.name);
        }
        // Settings of a different plugin are refused as well.
        for other in states.iter().filter(|s| *s != good) {
            assert!(Plugin::load(info, 48_000.0, 256, other).is_err(), "{}", info.name);
        }
    }
}

#[test]
fn wrong_files_give_errors() {
    let dir = plugins("wrong");
    let text = dir.0.join("text.vst3");
    std::fs::write(&text, "hello").unwrap();
    // A real DLL that is no plugin at all.
    let system = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32\\version.dll");
    for path in [text.as_path(), &system, Path::new("C:\\no\\such.vst3"), &dir.0, Path::new("")] {
        for format in [PluginFormat::Vst2, PluginFormat::Vst3] {
            assert!(probe(format, path).is_err(), "{}", path.display());
        }
    }
    let mut info = all(&dir).remove(1);
    for id in ["", "zz", "жжжжжжжжжжжжжжжж", &"0".repeat(32)] {
        info.class_id = id.into();
        assert!(Plugin::load(&info, 48_000.0, 256, &[]).is_err());
    }
}
