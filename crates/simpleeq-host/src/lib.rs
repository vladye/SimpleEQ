//! Hosting of 64-bit VST2 and VST3 effects.
//!
//! [`Plugin`] is the handle on the main thread (editor, settings), [`Processor`]
//! goes to the audio thread. Either may be dropped first.

mod audio;
mod blob;
mod library;
mod vst2;
mod vst3;
mod window;

use serde::{Deserialize, Serialize};
use simpleeq_core::model::PluginFormat;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use window::EditorWindow;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginInfo {
    pub format: PluginFormat,
    pub path: String,
    /// 32 hex digits for VST3, empty for VST2.
    pub class_id: String,
    pub name: String,
    pub vendor: String,
    pub is_instrument: bool,
}

/// Standard plugin folders that exist on this computer.
pub fn default_folders() -> Vec<PathBuf> {
    let var = |v: &str| std::env::var_os(v).map(PathBuf::from);
    let mut list = Vec::new();
    if let Some(common) = var("CommonProgramW6432").or_else(|| var("CommonProgramFiles")) {
        list.extend(["VST3", "VST2", "Steinberg\\VST2"].map(|d| common.join(d)));
    }
    if let Some(local) = var("LOCALAPPDATA") {
        list.push(local.join("Programs\\Common\\VST3"));
    }
    if let Some(programs) = var("ProgramW6432").or_else(|| var("ProgramFiles")) {
        list.extend(["VSTPlugins", "VstPlugins", "Steinberg\\VSTPlugins"].map(|d| programs.join(d)));
    }
    list.extend(vst2::registry_folder());
    let mut seen = Vec::new();
    list.retain(|p| {
        let key = p.to_string_lossy().trim_end_matches('\\').to_lowercase();
        p.is_dir() && !seen.contains(&key) && {
            seen.push(key);
            true
        }
    });
    list
}

/// Plugin files below `folders`. DLLs that are clearly not plugins are left out.
pub fn find_files(folders: &[PathBuf]) -> Vec<(PluginFormat, PathBuf)> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<(PluginFormat, PathBuf)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for path in entries.flatten().map(|e| e.path()) {
            let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            if ext == "vst3" && vst3::binary(&path).is_some() {
                out.push((PluginFormat::Vst3, path));
            } else if path.is_dir() {
                if depth < 8 {
                    walk(&path, depth + 1, out);
                }
            } else if ext == "dll" && library::read_exports(&path).is_some_and(|e| vst2::looks_right(&e)) {
                out.push((PluginFormat::Vst2, path));
            }
        }
    }
    let mut out = Vec::new();
    folders.iter().for_each(|f| walk(f, 0, &mut out));
    out.sort_by_key(|(_, p)| p.to_string_lossy().to_lowercase());
    out.dedup_by_key(|(_, p)| p.to_string_lossy().to_lowercase());
    out
}

/// Loads the binary and lists the plugins in it. A broken plugin can crash the
/// process, so call this in a child process.
pub fn probe(format: PluginFormat, path: &Path) -> Result<Vec<PluginInfo>, String> {
    match format {
        PluginFormat::Vst2 => vst2::probe(path),
        PluginFormat::Vst3 => vst3::probe(path),
    }
}

/// What both formats can do on the main thread.
trait Control {
    fn state(&self) -> Vec<u8>;
    fn latency(&self) -> usize;
    fn has_editor(&self) -> bool;
    /// Puts the editor into the window and gives the window its size.
    fn attach(&mut self, window: &EditorWindow) -> Result<(), String>;
    fn detach(&mut self);
    fn idle(&mut self);
}

/// Main-thread handle. Must be used and dropped on the thread that loaded it.
pub struct Plugin {
    // Field order matters: the editor window goes before the plugin itself.
    editor: Option<EditorWindow>,
    control: Box<dyn Control>,
    info: PluginInfo,
}

impl Plugin {
    /// `state` comes from [`Plugin::state`]; empty means the plugin's defaults.
    /// Damaged settings are an error and never reach the plugin.
    pub fn load(
        info: &PluginInfo,
        sample_rate: f32,
        max_block: usize,
        state: &[u8],
    ) -> Result<(Plugin, Processor), String> {
        let max_block = max_block.clamp(1, 65_536);
        let sample_rate = if sample_rate.is_finite() { sample_rate.clamp(8_000.0, 768_000.0) } else { 48_000.0 };
        let parts = if state.is_empty() { Vec::new() } else { blob::unpack(state)? };
        let (control, slot): (Box<dyn Control>, _) = match info.format {
            PluginFormat::Vst2 => {
                let (c, s) = vst2::load(Path::new(&info.path), sample_rate, max_block, &parts)?;
                (Box::new(c), s)
            }
            PluginFormat::Vst3 => {
                let (c, s) = vst3::load(Path::new(&info.path), &info.class_id, sample_rate, max_block, &parts)?;
                (Box::new(c), s)
            }
        };
        Ok((Plugin { editor: None, control, info: info.clone() }, Processor { slot }))
    }

    pub fn info(&self) -> &PluginInfo {
        &self.info
    }

    pub fn state(&self) -> Vec<u8> {
        self.control.state()
    }

    pub fn latency_frames(&self) -> usize {
        self.control.latency()
    }

    pub fn has_editor(&self) -> bool {
        self.control.has_editor()
    }

    /// Opens the editor, or brings it to the front when it is open already.
    pub fn open_editor(&mut self, title: &str) -> Result<(), String> {
        if self.editor_open() {
            if let Some(w) = &self.editor {
                w.show();
            }
            return Ok(());
        }
        self.close_editor();
        if !self.has_editor() {
            return Err("this plugin has no window of its own".into());
        }
        let window = EditorWindow::new(title)?;
        self.control.attach(&window)?;
        window.show();
        self.editor = Some(window);
        Ok(())
    }

    pub fn close_editor(&mut self) {
        if let Some(window) = self.editor.take() {
            self.control.detach();
            drop(window);
        }
    }

    pub fn editor_open(&self) -> bool {
        self.editor.as_ref().is_some_and(EditorWindow::is_open)
    }

    pub fn idle(&mut self) {
        if self.editor.is_some() && !self.editor_open() {
            self.close_editor();
        }
        self.control.idle();
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        self.close_editor();
    }
}

/// Audio-thread side of a plugin.
pub struct Processor {
    slot: Arc<audio::Slot>,
}

impl Processor {
    /// Processes interleaved audio in place. After the [`Plugin`] is gone, or while
    /// it restarts, the audio stays unchanged. Never allocates or blocks.
    pub fn process(&mut self, interleaved: &mut [f32], channels: usize) {
        self.slot.process(interleaved, channels);
    }
}
