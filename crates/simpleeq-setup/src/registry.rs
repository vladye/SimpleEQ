//! Registry access behind a trait, plus transactions that can be undone.
//! All keys are below HKEY_LOCAL_MACHINE.

pub type Result<T> = std::result::Result<T, String>;

pub const SZ: u32 = 1;
pub const DWORD: u32 = 4;
pub const MULTI_SZ: u32 = 7;

/// A value with its exact type and bytes, so it can be put back unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub kind: u32,
    pub data: Vec<u8>,
}

impl Value {
    pub fn sz(s: &str) -> Self {
        Self { kind: SZ, data: utf16(s.encode_utf16().chain([0])) }
    }

    pub fn multi<S: AsRef<str>>(items: &[S]) -> Self {
        let mut units: Vec<u16> =
            items.iter().flat_map(|s| s.as_ref().encode_utf16().chain([0]).collect::<Vec<_>>()).collect();
        units.push(0);
        Self { kind: MULTI_SZ, data: utf16(units) }
    }

    pub fn dword(v: u32) -> Self {
        Self { kind: DWORD, data: v.to_le_bytes().to_vec() }
    }

    pub fn as_dword(&self) -> Option<u32> {
        (self.kind == DWORD).then(|| self.data.as_slice().try_into().ok().map(u32::from_le_bytes))?
    }

    /// All non-empty strings of a text value; nothing for other types.
    pub fn strings(&self) -> Vec<String> {
        if !matches!(self.kind, 1 | 2 | MULTI_SZ) {
            return Vec::new();
        }
        let units: Vec<u16> = self.data.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
        units.split(|u| *u == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    }
}

fn utf16(units: impl IntoIterator<Item = u16>) -> Vec<u8> {
    units.into_iter().flat_map(u16::to_le_bytes).collect()
}

pub trait Registry {
    fn key_exists(&self, key: &str) -> Result<bool>;
    /// Empty when the key does not exist.
    fn subkeys(&self, key: &str) -> Result<Vec<String>>;
    /// Empty when the key does not exist.
    fn values(&self, key: &str) -> Result<Vec<(String, Value)>>;
    fn read(&self, key: &str, name: &str) -> Result<Option<Value>>;
    /// The parent key must exist.
    fn create_key(&mut self, key: &str) -> Result<()>;
    /// The key must have no subkeys.
    fn delete_key(&mut self, key: &str) -> Result<()>;
    fn write(&mut self, key: &str, name: &str, value: &Value) -> Result<()>;
    fn delete_value(&mut self, key: &str, name: &str) -> Result<()>;
}

enum Undo {
    Value(String, String, Option<Value>),
    Created(String),
    Deleted(String),
}

/// Remembers how to reverse every change.
pub struct Tx<'a> {
    pub reg: &'a mut dyn Registry,
    undo: Vec<Undo>,
}

impl<'a> Tx<'a> {
    /// Runs `f`; if it fails, everything it changed is put back.
    pub fn run<T>(reg: &'a mut dyn Registry, f: impl FnOnce(&mut Tx) -> Result<T>) -> Result<T> {
        let mut tx = Tx { reg, undo: Vec::new() };
        f(&mut tx).map_err(|e| match tx.rollback() {
            Ok(()) => e,
            Err(r) => format!("{e}. Restoring the previous state also failed: {r}"),
        })
    }

    fn rollback(&mut self) -> Result<()> {
        let mut first = Ok(());
        while let Some(u) = self.undo.pop() {
            let r = match u {
                Undo::Value(k, n, Some(v)) => self.reg.write(&k, &n, &v),
                Undo::Value(k, n, None) => self.reg.delete_value(&k, &n),
                Undo::Created(k) => self.reg.delete_key(&k),
                Undo::Deleted(k) => self.reg.create_key(&k),
            };
            first = first.and(r); // keep going: restore as much as possible
        }
        first
    }

    /// Creates the key and any missing parents.
    pub fn ensure_key(&mut self, key: &str) -> Result<()> {
        let ends = key.match_indices('\\').map(|(i, _)| i).chain([key.len()]);
        for end in ends {
            let part = &key[..end];
            if !self.reg.key_exists(part)? {
                self.reg.create_key(part)?;
                self.undo.push(Undo::Created(part.into()));
            }
        }
        Ok(())
    }

    pub fn write(&mut self, key: &str, name: &str, value: &Value) -> Result<()> {
        let old = self.reg.read(key, name)?;
        if old.as_ref() != Some(value) {
            self.reg.write(key, name, value)?;
            self.undo.push(Undo::Value(key.into(), name.into(), old));
        }
        Ok(())
    }

    pub fn delete_value(&mut self, key: &str, name: &str) -> Result<()> {
        if let Some(old) = self.reg.read(key, name)? {
            self.reg.delete_value(key, name)?;
            self.undo.push(Undo::Value(key.into(), name.into(), Some(old)));
        }
        Ok(())
    }

    /// Puts `name` back to `value`, where `None` means it did not exist.
    pub fn put_back(&mut self, key: &str, name: &str, value: &Option<Value>) -> Result<()> {
        match value {
            Some(v) => self.write(key, name, v),
            None => self.delete_value(key, name),
        }
    }

    pub fn delete_tree(&mut self, key: &str) -> Result<()> {
        if !self.reg.key_exists(key)? {
            return Ok(());
        }
        for sub in self.reg.subkeys(key)? {
            self.delete_tree(&format!("{key}\\{sub}"))?;
        }
        for (name, _) in self.reg.values(key)? {
            self.delete_value(key, &name)?;
        }
        self.reg.delete_key(key)?;
        self.undo.push(Undo::Deleted(key.into()));
        Ok(())
    }

    /// Deletes the key only when nothing is left in it.
    pub fn delete_if_empty(&mut self, key: &str) -> Result<()> {
        if self.reg.subkeys(key)?.is_empty() && self.reg.values(key)?.is_empty() {
            self.delete_tree(key)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::collections::BTreeMap;

    type Key = (String, BTreeMap<String, (String, Value)>);

    /// In-memory registry: names keep their case but compare without it.
    #[derive(Clone, Default, PartialEq, Debug)]
    pub struct Fake {
        pub keys: BTreeMap<String, Key>,
        /// Changes still allowed before every further one fails.
        pub fail_after: Option<usize>,
    }

    impl Fake {
        pub fn set(&mut self, key: &str, name: &str, value: Value) {
            let mut at = String::new();
            for part in key.split('\\') {
                at = if at.is_empty() { part.into() } else { format!("{at}\\{part}") };
                self.keys.entry(at.to_lowercase()).or_insert_with(|| (at.clone(), BTreeMap::new()));
            }
            let values = &mut self.keys.get_mut(&key.to_lowercase()).unwrap().1;
            values.insert(name.to_lowercase(), (name.into(), value));
        }

        fn change(&mut self) -> Result<()> {
            match &mut self.fail_after {
                Some(0) => {
                    // Fails once; the rollback after it must be able to work.
                    self.fail_after = None;
                    Err("simulated failure".into())
                }
                Some(n) => {
                    *n -= 1;
                    Ok(())
                }
                None => Ok(()),
            }
        }
    }

    impl Registry for Fake {
        fn key_exists(&self, key: &str) -> Result<bool> {
            Ok(self.keys.contains_key(&key.to_lowercase()))
        }
        fn subkeys(&self, key: &str) -> Result<Vec<String>> {
            let prefix = format!("{}\\", key.to_lowercase());
            Ok(self
                .keys
                .iter()
                .filter(|(k, _)| k.strip_prefix(&prefix).is_some_and(|r| !r.contains('\\')))
                .map(|(_, (name, _))| name[prefix.len()..].to_string())
                .collect())
        }
        fn values(&self, key: &str) -> Result<Vec<(String, Value)>> {
            Ok(self.keys.get(&key.to_lowercase()).map_or(vec![], |k| k.1.values().cloned().collect()))
        }
        fn read(&self, key: &str, name: &str) -> Result<Option<Value>> {
            Ok(self.keys.get(&key.to_lowercase()).and_then(|k| k.1.get(&name.to_lowercase())).map(|v| v.1.clone()))
        }
        fn create_key(&mut self, key: &str) -> Result<()> {
            self.change()?;
            let parent = key.rsplit_once('\\').map(|p| p.0.to_lowercase());
            assert!(parent.is_none_or(|p| self.keys.contains_key(&p)), "no parent for {key}");
            self.keys.insert(key.to_lowercase(), (key.into(), BTreeMap::new()));
            Ok(())
        }
        fn delete_key(&mut self, key: &str) -> Result<()> {
            self.change()?;
            assert!(self.subkeys(key)?.is_empty(), "{key} still has subkeys");
            self.keys.remove(&key.to_lowercase()).map(|_| ()).ok_or("no such key".into())
        }
        fn write(&mut self, key: &str, name: &str, value: &Value) -> Result<()> {
            self.change()?;
            let k = self.keys.get_mut(&key.to_lowercase()).ok_or("no such key")?;
            k.1.insert(name.to_lowercase(), (name.into(), value.clone()));
            Ok(())
        }
        fn delete_value(&mut self, key: &str, name: &str) -> Result<()> {
            self.change()?;
            let k = self.keys.get_mut(&key.to_lowercase()).ok_or("no such key")?;
            k.1.remove(&name.to_lowercase()).map(|_| ()).ok_or("no such value".into())
        }
    }
}
