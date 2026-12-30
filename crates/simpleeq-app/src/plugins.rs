//! Finding plugins and keeping the running ones in step with the profile.

use crate::audio::Audio;
use crate::i18n::t;
use simpleeq_core::bus::{Kind, MAX_BLOCK};
use simpleeq_core::model::{PluginEntry, PluginFormat, Settings};
use simpleeq_host::{Plugin, PluginInfo};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Handles `simpleeq --probe vst3 <path>`: loads one file and prints what is inside.
/// Runs in its own process, so a broken plugin cannot hurt the app.
pub fn probe_main(format: &str, path: &str) -> i32 {
    let format = if format == "vst2" { PluginFormat::Vst2 } else { PluginFormat::Vst3 };
    match simpleeq_host::probe(format, Path::new(path)) {
        Ok(list) => {
            // Plugins like to print too, so the answer is marked.
            println!("\nSIMPLEEQ:{}", serde_json::to_string(&list).unwrap_or_default());
            if let [one] = &list[..] {
                try_out(one);
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// Uses the plugin once the way SimpleEQ does later: some crash only when they get their settings back.
/// Whether the sound is any good does not matter here.
fn try_out(info: &PluginInfo) {
    let mut state = Vec::new();
    for _ in 0..2 {
        let Ok((plugin, mut processor)) = Plugin::load(info, 48_000.0, MAX_BLOCK, &state) else { return };
        processor.process(&mut [0.0; 960], 2);
        state = plugin.state();
    }
}

const CRASHED: &str = "crashed";

#[derive(Default)]
pub struct ScanState {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    pub found: Mutex<Vec<PluginInfo>>,
    pub failed: Mutex<Vec<String>>,
    finished: AtomicBool,
}

impl ScanState {
    pub fn busy(&self) -> bool {
        !self.finished.load(Relaxed)
    }
}

/// Looks only in the folders the user has chosen.
pub fn scan(folders: &[String]) -> Arc<ScanState> {
    let state = Arc::new(ScanState::default());
    if cfg!(test) {
        // Looking for real plugins would start copies of the test program.
        let made_up = |name: &str| PluginInfo {
            format: PluginFormat::Vst3,
            path: "C:\\none.vst3".into(),
            class_id: String::new(),
            name: name.into(),
            vendor: "Test".into(),
            is_instrument: false,
        };
        state.found.lock().unwrap().extend(["Перший", "Другий"].map(made_up));
        state.finished.store(true, Relaxed);
        return state;
    }
    let folders: Vec<PathBuf> = folders.iter().map(PathBuf::from).collect();
    let st = state.clone();
    std::thread::spawn(move || {
        let mut list = simpleeq_host::find_files(&folders);
        list.sort_by(|a, b| a.1.cmp(&b.1));
        list.dedup_by(|a, b| a.1 == b.1);
        st.total.store(list.len(), Relaxed);
        let files = Mutex::new(list);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    loop {
                        let Some((format, path)) = files.lock().unwrap().pop() else { break };
                        match probe_in_child(format, &path) {
                            Ok(list) => st.found.lock().unwrap().extend(list.into_iter().filter(|p| !p.is_instrument)),
                            // Any DLL can lie in a VST2 folder, so only VST3 failures are news.
                            Err(e) if format == PluginFormat::Vst2 && e != CRASHED => {}
                            Err(_) => st.failed.lock().unwrap().push(path.display().to_string()),
                        }
                        st.done.fetch_add(1, Relaxed);
                    }
                });
            }
        });
        st.found.lock().unwrap().sort_by_key(|p| p.name.to_lowercase());
        st.finished.store(true, Relaxed);
    });
    state
}

fn probe_in_child(format: PluginFormat, path: &Path) -> Result<Vec<PluginInfo>, String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(exe)
        .arg("--probe")
        .arg(if format == PluginFormat::Vst2 { "vst2" } else { "vst3" })
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;
    let answer = answer_in(child.stdout.take().expect("piped"));
    let started = Instant::now();
    let mut crashed = false;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                crashed = !matches!(status.code(), Some(0 | 1));
                break;
            }
            Ok(None) if started.elapsed() < Duration::from_secs(20) => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break; // it may have answered already and only be slow to start
            }
        }
    }
    let json = answer.recv_timeout(Duration::from_secs(1)).map_err(|_| "no answer")?;
    if crashed {
        return Err(CRASHED.into());
    }
    serde_json::from_str(&json).map_err(|e| e.to_string())
}

/// Waits for the marked line. A plugin may leave a helper program behind that keeps the output
/// open for ever, so nobody may wait for its end.
fn answer_in(out: impl std::io::Read + Send + 'static) -> mpsc::Receiver<String> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut out, mut line) = (BufReader::new(out), Vec::new());
        // Goes on after the answer: a full pipe would stop the plugin.
        while out.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if let Some(json) = line.strip_prefix(b"SIMPLEEQ:") {
                let _ = send.send(String::from_utf8_lossy(json).trim().to_owned());
            }
            line.clear();
        }
    });
    receive
}

struct Running {
    id: u64,
    plugin: Plugin,
}

/// Plugins of the current profile of one kind of sound. Lives on the main thread, as plugin windows must.
pub struct Rack {
    kind: Kind,
    running: Vec<Running>,
    /// Load errors by entry id, shown in the list.
    pub errors: HashMap<u64, String>,
    /// Latest settings of every plugin seen in this session.
    states: HashMap<u64, Vec<u8>>,
    order: Vec<(u64, bool)>,
    rate: u32,
    /// Written while a plugin loads. Still there at start-up: that plugin crashed us.
    marker: Option<PathBuf>,
}

impl Rack {
    pub fn new(kind: Kind, marker: Option<PathBuf>) -> Self {
        Self {
            kind,
            running: Vec::new(),
            errors: HashMap::new(),
            states: HashMap::new(),
            order: Vec::new(),
            rate: 0,
            marker,
        }
    }

    /// Switches off the plugin that crashed the app last time, and returns its name.
    pub fn recover(&self, settings: &mut Settings) -> Option<String> {
        let path = self.marker.as_ref()?;
        let id: u64 = std::fs::read_to_string(path).ok()?.trim().parse().ok()?;
        let _ = std::fs::remove_file(path);
        let mut name = None;
        for p in settings.all_plugins_mut().filter(|p| p.id == id) {
            p.enabled = false;
            name = Some(p.name.clone());
        }
        name
    }

    /// Starts, stops and reorders plugins until they match `wanted`.
    pub fn sync(&mut self, wanted: &[PluginEntry], sample_rate: u32, audio: &Audio) {
        let reload = self.rate != sample_rate;
        self.rate = sample_rate;
        let mut changed = false;
        let mut i = 0;
        while i < self.running.len() {
            if reload || !wanted.iter().any(|w| w.id == self.running[i].id) {
                let r = self.running.remove(i);
                self.states.insert(r.id, r.plugin.state());
                audio.remove(self.kind, r.id);
                changed = true;
            } else {
                i += 1;
            }
        }
        self.errors.retain(|id, _| wanted.iter().any(|w| w.id == *id));
        for w in wanted {
            // A disabled plugin is not started until it is needed.
            if !w.enabled || self.errors.contains_key(&w.id) || self.running.iter().any(|r| r.id == w.id) {
                continue;
            }
            match self.load(w, sample_rate) {
                Ok((plugin, processor)) => {
                    audio.insert(self.kind, w.id, processor);
                    self.running.push(Running { id: w.id, plugin });
                    changed = true;
                }
                Err(e) => {
                    self.errors.insert(w.id, e);
                }
            }
        }
        let order: Vec<_> = wanted.iter().map(|w| (w.id, w.enabled)).collect();
        if changed || order != self.order {
            audio.order(self.kind, order.clone());
            self.order = order;
        }
    }

    fn load(&self, w: &PluginEntry, rate: u32) -> Result<(Plugin, simpleeq_host::Processor), String> {
        if !Path::new(&w.path).exists() {
            return Err(t("Файл плагіна не знайдено", "Plugin file not found", "Файл плагина не найден").into());
        }
        let info = PluginInfo {
            format: w.format,
            path: w.path.clone(),
            class_id: w.class_id.clone(),
            name: w.name.clone(),
            vendor: w.vendor.clone(),
            is_instrument: false,
        };
        let state = self.states.get(&w.id).unwrap_or(&w.state);
        if let Some(m) = &self.marker {
            let _ = std::fs::write(m, w.id.to_string());
        }
        let result = Plugin::load(&info, rate as f32, MAX_BLOCK, state);
        if let Some(m) = &self.marker {
            let _ = std::fs::remove_file(m);
        }
        result
    }

    pub fn retry(&mut self, id: u64) {
        self.errors.remove(&id);
    }

    /// Starts the plugin over with its factory settings.
    pub fn reset(&mut self, id: u64, audio: &Audio) {
        audio.remove(self.kind, id);
        self.running.retain(|r| r.id != id);
        self.states.insert(id, Vec::new());
        self.errors.remove(&id);
        self.order.clear();
    }

    pub fn get(&mut self, id: u64) -> Option<&mut Plugin> {
        self.running.iter_mut().find(|r| r.id == id).map(|r| &mut r.plugin)
    }

    pub fn open_editors(&self) -> usize {
        self.running.iter().filter(|r| r.plugin.editor_open()).count()
    }

    pub fn idle(&mut self) {
        self.running.iter_mut().for_each(|r| r.plugin.idle());
    }

    fn is_on(&self, id: u64) -> bool {
        self.order.contains(&(id, true))
    }

    /// Whether a running plugin should get sound.
    pub fn any_active(&self) -> bool {
        self.running.iter().any(|r| self.is_on(r.id))
    }

    pub fn latency_frames(&self) -> usize {
        self.running.iter().filter(|r| self.is_on(r.id)).map(|r| r.plugin.latency_frames()).sum()
    }

    /// Gives a copied entry its own identity but the same sound.
    pub fn fork_entry(&mut self, e: &mut PluginEntry) {
        let state = match self.running.iter().find(|r| r.id == e.id) {
            Some(r) => r.plugin.state(),
            None => self.states.get(&e.id).cloned().unwrap_or_else(|| e.state.clone()),
        };
        e.id = new_id();
        e.state = state;
    }

    /// Copies current plugin settings into `settings` before saving.
    pub fn store_states(&mut self, settings: &mut Settings) {
        for r in &self.running {
            self.states.insert(r.id, r.plugin.state());
        }
        for e in settings.all_plugins_mut() {
            if let Some(s) = self.states.get(&e.id) {
                e.state.clone_from(s);
            }
        }
    }

    pub fn shut_down(&mut self, audio: &Audio) {
        for r in self.running.drain(..) {
            audio.remove(self.kind, r.id);
        }
    }
}

pub fn new_id() -> u64 {
    static LAST: Mutex<u64> = Mutex::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    let mut last = LAST.lock().unwrap();
    *last = nanos.max(*last + 1);
    *last
}

pub fn entry(info: &PluginInfo) -> PluginEntry {
    PluginEntry {
        id: new_id(),
        format: info.format,
        path: info.path.clone(),
        class_id: info.class_id.clone(),
        name: info.name.clone(),
        vendor: info.vendor.clone(),
        enabled: true,
        state: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_does_not_wait_for_the_end_of_the_output() {
        /// Prints something and then stays open, as with a helper program that never ends.
        struct Open(&'static [u8]);
        impl std::io::Read for Open {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0.is_empty() {
                    std::thread::sleep(Duration::from_secs(3600));
                }
                self.0.read(buf)
            }
        }
        let wait = Duration::from_secs(5);
        assert_eq!(answer_in(Open(b"hello\n\nSIMPLEEQ:[1]\r\nbye")).recv_timeout(wait).unwrap(), "[1]");
        assert!(answer_in(&b"only noise"[..]).recv_timeout(wait).is_err());
    }
}
