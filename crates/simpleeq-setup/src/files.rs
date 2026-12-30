//! Writes and removes the DLL, which Windows may be using at that moment.

use crate::registry::Result;
use crate::winreg::wide;
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::null;
use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};

pub const DLL: &str = "simpleeq_apo.dll";

fn fail(what: &str, path: &Path, e: std::io::Error) -> String {
    format!("Cannot {what} {}: {e}", path.display())
}

/// A written DLL that can still be taken back.
pub struct Copied {
    target: PathBuf,
    old: Option<PathBuf>,
    made_dir: bool,
    changed: bool,
}

pub fn write_dll(bytes: &[u8], dir: &Path) -> Result<Copied> {
    if !bytes.starts_with(b"MZ") {
        return Err("The audio module is damaged".into());
    }
    let target = dir.join(DLL);
    let mut c = Copied { target: target.clone(), old: None, made_dir: false, changed: false };
    if fs::read(&target).is_ok_and(|now| now == bytes) {
        return Ok(c);
    }
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|e| fail("create", dir, e))?;
        c.made_dir = true;
    }
    if target.exists() {
        // A loaded DLL cannot be overwritten, but it can be renamed.
        let old = free_name(&target);
        fs::rename(&target, &old).map_err(|e| fail("replace", &target, e))?;
        c.old = Some(old);
    }
    c.changed = true;
    if let Err(e) = fs::write(&target, bytes) {
        c.revert();
        return Err(fail("write", &target, e));
    }
    Ok(c)
}

impl Copied {
    pub fn target(&self) -> &Path {
        &self.target
    }

    pub fn revert(self) {
        if self.changed {
            let _ = fs::remove_file(&self.target);
        }
        if let Some(old) = &self.old {
            let _ = fs::rename(old, &self.target);
        }
        if let (true, Some(dir)) = (self.made_dir, self.target.parent()) {
            let _ = fs::remove_dir(dir);
        }
    }

    pub fn keep(self) {
        if let Some(old) = &self.old {
            remove_even_if_loaded(old);
        }
    }
}

fn free_name(path: &Path) -> PathBuf {
    (0..).map(|i| path.with_extension(format!("old{i}"))).find(|p| !p.exists()).expect("endless")
}

fn remove_even_if_loaded(path: &Path) {
    if fs::remove_file(path).is_err() && path.exists() {
        // SAFETY: valid string; null target means delete.
        unsafe { MoveFileExW(wide(&path.to_string_lossy()).as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
    }
}

/// Removes the DLL and leftovers of older versions. What is still loaded goes
/// away at the next restart.
pub fn remove_dll(dir: &Path) {
    let target = dir.join(DLL);
    if fs::remove_file(&target).is_err() && target.exists() {
        let old = free_name(&target);
        if fs::rename(&target, &old).is_err() {
            remove_even_if_loaded(&target);
        }
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with("simpleeq_apo.old") {
            remove_even_if_loaded(&entry.path());
        }
    }
    let _ = fs::remove_dir(dir); // only succeeds when empty
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("simpleeq-files-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copy_revert_and_remove() {
        let root = temp("a");
        let (v1, v2, dir) = (b"MZ one", b"MZ two", root.join("SimpleEQ"));

        write_dll(v1, &dir).unwrap().revert();
        assert!(!dir.exists(), "revert leaves nothing");

        write_dll(v1, &dir).unwrap().keep();
        write_dll(v2, &dir).unwrap().revert();
        assert_eq!(fs::read(dir.join(DLL)).unwrap(), b"MZ one");
        write_dll(v2, &dir).unwrap().keep();
        assert_eq!(fs::read(dir.join(DLL)).unwrap(), b"MZ two");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        assert!(write_dll(b"", &dir).is_err());
        assert!(write_dll(b"text", &dir).is_err());

        remove_dll(&dir);
        assert!(!dir.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
