//! Finding out what a plugin binary is, and loading it.

use std::ffi::{CStr, c_void};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};

/// What the headers of a DLL say, read without running any of its code.
pub struct Exports {
    pub x64: bool,
    pub names: Vec<String>,
}

impl Exports {
    pub fn has(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }
}

/// `None` when the file is not a Windows DLL. Reads only the parts it needs.
pub fn read_exports(path: &Path) -> Option<Exports> {
    let mut f = File::open(path).ok()?;
    let mut at = |offset: u64, len: usize| -> Option<Vec<u8>> {
        let mut buf = vec![0; len];
        f.seek(SeekFrom::Start(offset)).ok()?;
        f.read_exact(&mut buf).ok()?;
        Some(buf)
    };
    let u16_at = |b: &[u8], o: usize| Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?));
    let u32_at = |b: &[u8], o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?));

    let dos = at(0, 64)?;
    if &dos[..2] != b"MZ" {
        return None;
    }
    let pe = u32_at(&dos, 60)? as u64;
    let head = at(pe, 24)?;
    if &head[..4] != b"PE\0\0" {
        return None;
    }
    let x64 = u16_at(&head, 4)? == 0x8664;
    let sections = u16_at(&head, 6)? as usize;
    let opt_len = u16_at(&head, 20)? as usize;
    let opt = at(pe + 24, opt_len)?;
    // The data directory starts later in 64-bit files.
    let dir = if u16_at(&opt, 0)? == 0x20B { 112 } else { 96 };
    let export_rva = u32_at(&opt, dir).unwrap_or(0);
    let none = Exports { x64, names: Vec::new() };
    if export_rva == 0 {
        return Some(none);
    }
    let table = at(pe + 24 + opt_len as u64, sections * 40)?;
    let to_offset = |rva: u32| -> Option<u64> {
        table.as_chunks::<40>().0.iter().find_map(|s| {
            let (start, size, raw) = (u32_at(s, 12)?, u32_at(s, 16)?, u32_at(s, 20)?);
            (rva >= start && rva - start < size).then(|| raw as u64 + (rva - start) as u64)
        })
    };
    let exports = at(to_offset(export_rva)?, 40)?;
    let count = (u32_at(&exports, 24)? as usize).min(65_536);
    let list = at(to_offset(u32_at(&exports, 32)?)?, count * 4)?;
    let mut names = Vec::new();
    for rva in list.as_chunks::<4>().0 {
        let Some(offset) = to_offset(u32_at(rva, 0)?) else { continue };
        // Entry points have short names, longer ones are of no interest.
        let Some(text) = (1..=40).rev().step_by(13).find_map(|n| at(offset, n)) else { continue };
        if let Ok(s) = CStr::from_bytes_until_nul(&text) {
            names.push(s.to_string_lossy().into_owned());
        }
    }
    Some(Exports { x64, names })
}

pub struct Library(*mut c_void);

impl Library {
    pub fn open(path: &Path) -> Result<Library, String> {
        // Forward slashes break the "look next to the DLL first" search mode.
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .map(|c| if c == b'/' as u16 { b'\\' as u16 } else { c })
            .chain([0])
            .collect();
        // SAFETY: `wide` is zero terminated and outlives the call.
        let h = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if h.is_null() {
            return Err(format!("Windows could not load it: {}", std::io::Error::last_os_error()));
        }
        Ok(Library(h))
    }

    /// # Safety
    /// `F` must be the real function pointer type of the symbol, and the result
    /// must not be used after the library is dropped.
    pub unsafe fn get<F: Copy>(&self, name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<usize>()) };
        let p = unsafe { GetProcAddress(self.0 as _, name.as_ptr() as *const u8) }?;
        Some(unsafe { std::mem::transmute_copy(&p) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: the handle came from LoadLibraryExW and is released once.
        unsafe { FreeLibrary(self.0 as _) };
    }
}
