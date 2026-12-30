//! The real registry.
//!
//! Endpoint keys belong to SYSTEM, and administrators may only set values there.
//! When that is not enough, keys are opened with the backup and restore
//! privileges, which administrators hold. That bypasses the access list for one
//! handle, so owners and permissions are never changed and need no restoring.

use crate::registry::{Registry, Result, Value};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn explain(code: u32) -> String {
    let text = std::io::Error::from_raw_os_error(code as i32).to_string();
    if code == ERROR_ACCESS_DENIED { format!("{text} (administrator rights are needed)") } else { text }
}

/// Backup and restore privileges, on while this value lives.
struct Privileges {
    token: HANDLE,
    before: Vec<TOKEN_PRIVILEGES>,
}

impl Privileges {
    fn enable() -> Result<Self> {
        // SAFETY: plain calls with valid pointers; the token is closed in Drop.
        unsafe {
            let mut token = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
                return Err(explain(GetLastError()));
            }
            let mut me = Self { token, before: Vec::new() };
            for name in ["SeBackupPrivilege", "SeRestorePrivilege"] {
                let mut luid = LUID { LowPart: 0, HighPart: 0 };
                if LookupPrivilegeValueW(null(), wide(name).as_ptr(), &mut luid) == 0 {
                    return Err(explain(GetLastError()));
                }
                let want = TOKEN_PRIVILEGES {
                    PrivilegeCount: 1,
                    Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
                };
                let mut old: TOKEN_PRIVILEGES = std::mem::zeroed();
                let mut size = 0;
                let len = size_of::<TOKEN_PRIVILEGES>() as u32;
                let ok = AdjustTokenPrivileges(token, 0, &want, len, &mut old, &mut size);
                // Success with ERROR_NOT_ALL_ASSIGNED means we do not have it.
                let code = GetLastError();
                if ok == 0 || code != ERROR_SUCCESS {
                    return Err(explain(ERROR_ACCESS_DENIED));
                }
                me.before.push(old);
            }
            Ok(me)
        }
    }
}

impl Drop for Privileges {
    fn drop(&mut self) {
        // SAFETY: restores the state saved above; a count of 0 means "was already on".
        unsafe {
            for old in self.before.iter().filter(|o| o.PrivilegeCount > 0) {
                AdjustTokenPrivileges(self.token, 0, old, 0, null_mut(), null_mut());
            }
            CloseHandle(self.token);
        }
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by us, closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    /// `Ok(None)` when the key does not exist.
    fn open(root: HKEY, path: &str, access: u32) -> Result<Option<Self>> {
        let mut h = null_mut();
        let name = wide(path);
        // SAFETY: valid strings and out pointer.
        let code = unsafe { RegOpenKeyExW(root, name.as_ptr(), 0, access | KEY_WOW64_64KEY, &mut h) };
        match code {
            ERROR_SUCCESS => Ok(Some(Self(h))),
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
            c => Err(format!("Cannot open HKLM\\{path}: {}", explain(c))),
        }
    }

    fn open_to_write(root: HKEY, path: &str) -> Result<Self> {
        match Self::open(root, path, KEY_QUERY_VALUE | KEY_SET_VALUE) {
            Ok(Some(k)) => Ok(k),
            Ok(None) => Err(format!("HKLM\\{path} does not exist")),
            Err(_) => Self::forced(root, path),
        }
    }

    /// Opens or creates the key by privilege instead of by its access list.
    fn forced(root: HKEY, path: &str) -> Result<Self> {
        let _on = Privileges::enable()?;
        Self::create(root, path, REG_OPTION_BACKUP_RESTORE)
    }

    fn create(root: HKEY, path: &str, options: u32) -> Result<Self> {
        let mut h = null_mut();
        // SAFETY: valid strings and out pointers.
        let code = unsafe {
            RegCreateKeyExW(
                root,
                wide(path).as_ptr(),
                0,
                null(),
                options,
                KEY_READ | KEY_WRITE | KEY_WOW64_64KEY,
                null(),
                &mut h,
                null_mut(),
            )
        };
        if code == ERROR_SUCCESS { Ok(Self(h)) } else { Err(format!("Cannot create HKLM\\{path}: {}", explain(code))) }
    }
}

/// The registry below one root key.
pub struct WinRegistry(HKEY);

impl WinRegistry {
    pub fn machine() -> Self {
        Self(HKEY_LOCAL_MACHINE)
    }
}

impl Registry for WinRegistry {
    fn key_exists(&self, key: &str) -> Result<bool> {
        Ok(Key::open(self.0, key, KEY_QUERY_VALUE)?.is_some())
    }

    fn subkeys(&self, key: &str) -> Result<Vec<String>> {
        let Some(k) = Key::open(self.0, key, KEY_READ)? else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: the buffer and its length match; key names are at most 255 characters.
            let code = unsafe {
                RegEnumKeyExW(k.0, i, name.as_mut_ptr(), &mut len, null(), null_mut(), null_mut(), null_mut())
            };
            match code {
                ERROR_SUCCESS => out.push(String::from_utf16_lossy(&name[..len as usize])),
                ERROR_NO_MORE_ITEMS => break,
                c => return Err(format!("Cannot list HKLM\\{key}: {}", explain(c))),
            }
        }
        Ok(out)
    }

    fn values(&self, key: &str) -> Result<Vec<(String, Value)>> {
        let Some(k) = Key::open(self.0, key, KEY_READ)? else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for i in 0.. {
            let mut name = vec![0u16; 16_384];
            let mut len = name.len() as u32;
            // SAFETY: the buffer and its length match.
            let code = unsafe {
                RegEnumValueW(k.0, i, name.as_mut_ptr(), &mut len, null(), null_mut(), null_mut(), null_mut())
            };
            match code {
                ERROR_SUCCESS => {
                    let name = String::from_utf16_lossy(&name[..len as usize]);
                    if let Some(v) = self.read(key, &name)? {
                        out.push((name, v));
                    }
                }
                ERROR_NO_MORE_ITEMS => break,
                c => return Err(format!("Cannot list HKLM\\{key}: {}", explain(c))),
            }
        }
        Ok(out)
    }

    fn read(&self, key: &str, name: &str) -> Result<Option<Value>> {
        let Some(k) = Key::open(self.0, key, KEY_QUERY_VALUE)? else { return Ok(None) };
        let wname = wide(name);
        let mut data = vec![0u8; 512];
        loop {
            let (mut kind, mut len) = (0, data.len() as u32);
            // SAFETY: the buffer and its length match.
            let code = unsafe { RegQueryValueExW(k.0, wname.as_ptr(), null(), &mut kind, data.as_mut_ptr(), &mut len) };
            match code {
                ERROR_SUCCESS => {
                    data.truncate(len as usize);
                    return Ok(Some(Value { kind, data }));
                }
                ERROR_MORE_DATA => data.resize(len as usize + 64, 0),
                ERROR_FILE_NOT_FOUND => return Ok(None),
                c => return Err(format!("Cannot read HKLM\\{key}: {}", explain(c))),
            }
        }
    }

    fn create_key(&mut self, key: &str) -> Result<()> {
        Key::create(self.0, key, REG_OPTION_NON_VOLATILE).or_else(|_| Key::forced(self.0, key)).map(|_| ())
    }

    fn delete_key(&mut self, key: &str) -> Result<()> {
        // SAFETY: valid string.
        let delete = || unsafe { RegDeleteKeyExW(self.0, wide(key).as_ptr(), KEY_WOW64_64KEY, 0) };
        match delete() {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            c => Err(format!("Cannot delete HKLM\\{key}: {}", explain(c))),
        }
    }

    fn write(&mut self, key: &str, name: &str, value: &Value) -> Result<()> {
        let k = Key::open_to_write(self.0, key)?;
        let len = value.data.len() as u32;
        // SAFETY: pointer and length describe the same buffer.
        let code = unsafe { RegSetValueExW(k.0, wide(name).as_ptr(), 0, value.kind, value.data.as_ptr(), len) };
        if code == ERROR_SUCCESS { Ok(()) } else { Err(format!("Cannot write to HKLM\\{key}: {}", explain(code))) }
    }

    fn delete_value(&mut self, key: &str, name: &str) -> Result<()> {
        let k = Key::open_to_write(self.0, key)?;
        // SAFETY: valid string.
        match unsafe { RegDeleteValueW(k.0, wide(name).as_ptr()) } {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            c => Err(format!("Cannot delete a value in HKLM\\{key}: {}", explain(c))),
        }
    }
}

/// Tells whether something below a key of the local machine has changed.
pub struct Changes {
    key: HKEY,
    event: HANDLE,
}

impl Changes {
    pub fn below(path: &str) -> Self {
        let (mut key, path) = (null_mut(), wide(path));
        // SAFETY: valid string and out pointer. A failure leaves the key null, which is checked.
        let me = unsafe {
            RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_NOTIFY | KEY_WOW64_64KEY, &mut key);
            Self { key, event: CreateEventW(null(), 0, 0, null()) }
        };
        me.ask();
        me
    }

    fn ask(&self) {
        let what = REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET;
        // SAFETY: both handles live as long as this value.
        unsafe { RegNotifyChangeKeyValue(self.key, 1, what, self.event, 1) };
    }

    /// Since the last call. Always true when Windows does not say.
    pub fn any(&self) -> bool {
        // SAFETY: our own event.
        let changed = self.key.is_null() || unsafe { WaitForSingleObject(self.event, 0) } == WAIT_OBJECT_0;
        if changed {
            self.ask();
        }
        changed
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        // SAFETY: opened in `below`, closed once.
        unsafe {
            RegCloseKey(self.key);
            CloseHandle(self.event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Tx;

    /// Uses the real API on a temporary key of the current user.
    #[test]
    fn real_calls_on_a_scratch_key() {
        let mut reg = WinRegistry(HKEY_CURRENT_USER);
        let root = format!(r"Software\SimpleEQTest{}", std::process::id());
        let sub = format!(r"{root}\a\b");
        let odd = Value { kind: 7, data: vec![65, 0, 0] }; // malformed on purpose
        let long = Value::sz(&"x".repeat(5_000));

        let failed: Result<()> = Tx::run(&mut reg, |tx| {
            tx.ensure_key(&sub)?;
            tx.write(&sub, "", &long)?;
            Err("stop".into())
        });
        assert_eq!(failed, Err("stop".into()));
        assert!(!reg.key_exists(&root).unwrap(), "rolled back completely");

        Tx::run(&mut reg, |tx| {
            tx.ensure_key(&sub)?;
            tx.write(&sub, "", &long)?;
            tx.write(&sub, "{x},5", &odd)
        })
        .unwrap();
        assert_eq!(reg.read(&sub, "").unwrap(), Some(long));
        assert_eq!(reg.read(&sub, "{X},5").unwrap(), Some(odd));
        assert_eq!(reg.read(&sub, "nope").unwrap(), None);
        assert_eq!(reg.values(&sub).unwrap().len(), 2);
        assert_eq!(reg.subkeys(&root).unwrap(), ["a"]);

        Tx::run(&mut reg, |tx| tx.delete_tree(&root)).unwrap();
        assert!(!reg.key_exists(&root).unwrap());
    }
}
