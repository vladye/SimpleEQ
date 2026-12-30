//! Decides what to change in the registry. Works on any `Registry`, so all of
//! it is tested without touching the real one.

use crate::registry::*;

/// Same as `simpleeq_apo::CLSID_SIMPLEEQ` (a test compares them).
pub const CLSID: &str = "{D203FA76-DC99-4021-8808-01DB24E350BB}";
pub const RENDER: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";
pub const CAPTURE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
pub const AUDIO: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Audio";
pub const UNPROTECTED: &str = "DisableProtectedAudioDG";
pub const CLASSES: &str = r"SOFTWARE\Classes\CLSID";
pub const APOS: &str = r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects";
pub const SIMPLEEQ: &str = r"SOFTWARE\SimpleEQ";
const BACKUP: &str = r"SOFTWARE\SimpleEQ\Backup";
/// What `other_effect` answers when another system-wide equalizer is there.
pub const OTHER_EQUALIZER: &str = "equalizer";
const OTHER_EQ: &str = r"SOFTWARE\EqualizerAPO";
/// The other equalizer as pre-mix/stream effect, and as post-mix/mode/endpoint effect.
const OTHER_EQ_PRE: &str = "{EACD2258-FCAC-4FF4-B36D-419E924A6D79}";
const OTHER_EQ_POST: &str = "{EC1CC9CE-FAED-4822-828A-82A81A6F018F}";

const DEFAULT_MODE: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
const NO_CLASS: &str = "{00000000-0000-0000-0000-000000000000}";
/// "Disable all enhancements" switch of an endpoint.
const DISABLE_FX: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";
/// Names of values that did not exist before.
const ABSENT: &str = "SimpleEQ.Absent";
const KEY_CREATED: &str = "SimpleEQ.FxKeyCreated";

// PKEY_FX_*: legacy pre-mix and post-mix, stream, mode and endpoint effects, and
// the "composite" lists that chain several effects in one stage.
const PRE_MIX: u32 = 1;
const POST_MIX: u32 = 2;
const STREAM: u32 = 5;
const MODE: u32 = 6;
const ENDPOINT: u32 = 7;
const STREAM_LIST: u32 = 13;
const MODE_LIST: u32 = 14;
const ENDPOINT_LIST: u32 = 15;
const STAGES: [u32; 6] = [ENDPOINT, ENDPOINT_LIST, MODE, MODE_LIST, STREAM, STREAM_LIST];

/// Where SimpleEQ sits. The endpoint stage is best: it runs once per device, for
/// every program. The others are for devices on which Windows does not offer it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    Endpoint,
    Mode,
    Stream,
}

impl Stage {
    pub const ALL: [Stage; 3] = [Stage::Endpoint, Stage::Mode, Stage::Stream];

    fn single(self) -> u32 {
        match self {
            Stage::Endpoint => ENDPOINT,
            Stage::Mode => MODE,
            Stage::Stream => STREAM,
        }
    }
    fn list(self) -> u32 {
        match self {
            Stage::Endpoint => ENDPOINT_LIST,
            Stage::Mode => MODE_LIST,
            Stage::Stream => STREAM_LIST,
        }
    }
}

pub fn fx(pid: u32) -> String {
    format!("{{d04e05a6-594b-4fb6-a80d-01af5eed7d1d}},{pid}")
}
fn modes(pid: u32) -> String {
    format!("{{d3993a3f-99c2-4402-b5ec-a92a0367664b}},{pid}")
}
/// Endpoint GUIDs are unique, so the place follows from the id.
pub fn is_input(reg: &dyn Registry, device: &str) -> Result<bool> {
    reg.key_exists(&format!(r"{CAPTURE}\{device}"))
}
pub fn fx_key(reg: &dyn Registry, device: &str) -> Result<String> {
    let root = if is_input(reg, device)? { CAPTURE } else { RENDER };
    Ok(format!(r"{root}\{device}\FxProperties"))
}
fn is_ours(clsid: &str) -> bool {
    clsid.eq_ignore_ascii_case(CLSID)
}

/// Effects listed in one stage, without empty entries.
fn classes(reg: &dyn Registry, key: &str, pid: u32) -> Result<Vec<String>> {
    let v = reg.read(key, &fx(pid))?;
    Ok(v.map_or(vec![], |v| v.strings()).into_iter().filter(|c| c != NO_CLASS).collect())
}

pub fn is_installed_on(reg: &dyn Registry, device: &str) -> Result<bool> {
    Ok(stage_of(reg, device)?.is_some())
}

/// The stage SimpleEQ has on this device now.
pub fn stage_of(reg: &dyn Registry, device: &str) -> Result<Option<Stage>> {
    let key = fx_key(reg, device)?;
    for stage in Stage::ALL {
        for pid in [stage.single(), stage.list()] {
            if classes(reg, &key, pid)?.iter().any(|c| is_ours(c)) {
                return Ok(Some(stage));
            }
        }
    }
    Ok(None)
}

/// SimpleEQ takes the place of another system-wide equalizer on a device: two in a row would
/// only confuse. What that one had replaced there comes back into the chain.
fn without_other_equalizer(reg: &dyn Registry, device: &str, class: &str) -> Result<Option<String>> {
    let child = if class.eq_ignore_ascii_case(OTHER_EQ_PRE) {
        "PreMixChild"
    } else if class.eq_ignore_ascii_case(OTHER_EQ_POST) {
        "PostMixChild"
    } else {
        return Ok(Some(class.into()));
    };
    let saved = reg.read(&format!(r"{OTHER_EQ}\Child APOs\{device}"), child)?;
    let saved = saved.and_then(|v| v.strings().into_iter().next()).unwrap_or_default();
    let is_class = saved.len() == NO_CLASS.len() && saved.starts_with('{') && saved.ends_with('}');
    let itself = [OTHER_EQ_PRE, OTHER_EQ_POST].iter().any(|c| saved.eq_ignore_ascii_case(c));
    Ok((is_class && !itself && saved != NO_CLASS).then_some(saved))
}

/// Name of another vendor's effect on this device. Effects that ship with Windows do not count.
pub fn other_effect(reg: &dyn Registry, device: &str) -> Result<Option<String>> {
    let key = fx_key(reg, device)?;
    for pid in [ENDPOINT_LIST, ENDPOINT, MODE_LIST, MODE, STREAM_LIST, STREAM, POST_MIX, PRE_MIX] {
        for class in classes(reg, &key, pid)?.iter().filter(|c| !is_ours(c)) {
            let info = format!(r"{APOS}\{class}");
            let text = |name| -> Result<String> {
                Ok(reg.read(&info, name)?.and_then(|v| v.strings().into_iter().next()).unwrap_or_default())
            };
            let name = text("FriendlyName")?;
            if name == "EqualizerAPO" {
                return Ok(Some(OTHER_EQUALIZER.into()));
            }
            if !text("Copyright")?.to_lowercase().contains("microsoft") {
                return Ok(Some(if name.is_empty() { "?".into() } else { name }));
            }
        }
    }
    Ok(None)
}

/// Values to set on an endpoint so that SimpleEQ runs in `stage`, after the effects already there.
fn wanted(reg: &dyn Registry, device: &str, key: &str, stage: Stage) -> Result<Vec<(String, Value)>> {
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut set = |name: String, value: Value| {
        out.retain(|(n, _)| *n != name);
        out.push((name, value));
    };
    let mut now = std::collections::BTreeMap::new();
    for pid in STAGES.into_iter().chain([PRE_MIX, POST_MIX]) {
        let found = classes(reg, key, pid)?;
        let mut kept = Vec::new();
        for class in &found {
            kept.extend(without_other_equalizer(reg, device, class)?);
        }
        if kept != found {
            let is_list = [STREAM_LIST, MODE_LIST, ENDPOINT_LIST].contains(&pid);
            let single = || Value::sz(kept.first().map_or(NO_CLASS, |c| c));
            set(fx(pid), if is_list { Value::multi(&kept) } else { single() });
        }
        now.insert(pid, kept);
    }

    // Windows ignores the old pre-mix/post-mix pair once a newer stage is present,
    // so effects registered the old way move to the matching new stages.
    let mut need_mode = vec![stage.single()];
    let modern = STAGES.iter().any(|pid| now[pid].iter().any(|c| !is_ours(c)));
    if !modern && !STAGES.iter().any(|pid| !now[pid].is_empty()) {
        for (old, new) in [(PRE_MIX, STREAM), (POST_MIX, MODE)] {
            if let Some(class) = now[&old].first().cloned() {
                set(fx(new), Value::sz(&class));
                now.insert(new, vec![class]);
                need_mode.push(new);
            }
        }
    }

    let mut list = now[&stage.list()].clone();
    if !list.is_empty() {
        if !list.iter().any(|c| is_ours(c)) {
            list.push(CLSID.into());
            set(fx(stage.list()), Value::multi(&list));
        }
    } else if let Some(other) = now[&stage.single()].iter().find(|c| !is_ours(c)) {
        set(fx(stage.list()), Value::multi(&[other.as_str(), CLSID]));
    } else {
        set(fx(stage.single()), Value::sz(CLSID));
    }

    for pid in need_mode {
        // The mode lists use the same numbers as the stages: 5, 6, 7.
        if reg.read(key, &modes(pid))?.is_none() {
            out.push((modes(pid), Value::multi(&[DEFAULT_MODE])));
        }
    }
    if reg.read(key, DISABLE_FX)?.and_then(|v| v.as_dword()).is_some_and(|v| v != 0) {
        out.push((DISABLE_FX.into(), Value::dword(0)));
    }
    Ok(out)
}

/// A device that already has SimpleEQ keeps its stage, whatever `stage` says.
pub fn install_device(tx: &mut Tx, device: &str, stage: Stage) -> Result<()> {
    let key = fx_key(tx.reg, device)?;
    let stage = stage_of(tx.reg, device)?.unwrap_or(stage);
    let store = format!(r"{BACKUP}\{device}");
    let written = format!(r"{store}\Written");
    if !is_installed_on(tx.reg, device)? {
        // The device is in its own state now, so any older backup is out of date
        // (for example, a driver update has reset the device).
        tx.delete_tree(&store)?;
    }
    let plan = wanted(tx.reg, device, &key, stage)?;
    if plan.is_empty() {
        return Ok(());
    }

    // Save everything first, change afterwards. A name already saved is kept.
    tx.ensure_key(&written)?;
    if !tx.reg.key_exists(&key)? {
        tx.write(&store, KEY_CREATED, &Value::dword(1))?;
    }
    let mut absent = tx.reg.read(&store, ABSENT)?.map_or(vec![], |v| v.strings());
    for (name, value) in &plan {
        let saved = absent.contains(name) || tx.reg.read(&store, name)?.is_some();
        if !saved {
            match tx.reg.read(&key, name)? {
                Some(old) => tx.write(&store, name, &old)?,
                None => absent.push(name.clone()),
            }
        }
        tx.write(&written, name, value)?;
    }
    if !absent.is_empty() {
        tx.write(&store, ABSENT, &Value::multi(&absent))?;
    }

    tx.ensure_key(&key)?;
    for (name, value) in &plan {
        tx.write(&key, name, value)?;
    }
    Ok(())
}

pub fn uninstall_device(tx: &mut Tx, device: &str) -> Result<()> {
    let key = fx_key(tx.reg, device)?;
    let store = format!(r"{BACKUP}\{device}");
    let written = format!(r"{store}\Written");

    // Our class goes last: while it is there, the backup is known to be valid.
    let is_class = |n: &str| STAGES.iter().any(|pid| n == fx(*pid));
    let mut values = tx.reg.values(&written)?;
    values.sort_by_key(|(n, _)| is_class(n));
    for (name, ours) in values {
        // Whatever somebody else changed since then stays theirs.
        if tx.reg.read(&key, &name)?.as_ref() == Some(&ours) {
            let old = tx.reg.read(&store, &name)?;
            tx.put_back(&key, &name, &old)?;
        }
    }
    // Still listed? Then the value was edited after us, or the backup is gone.
    for pid in STAGES {
        let name = fx(pid);
        let Some(now) = tx.reg.read(&key, &name)? else { continue };
        let left: Vec<String> = now.strings().into_iter().filter(|c| !is_ours(c)).collect();
        if left.len() == now.strings().len() {
            continue;
        }
        let rest = (!left.is_empty()).then(|| Value::multi(&left));
        tx.put_back(&key, &name, &rest)?;
    }
    if tx.reg.read(&store, KEY_CREATED)?.is_some() {
        tx.delete_if_empty(&key)?;
    }
    tx.delete_tree(&store)
}

/// Registers the DLL and lets Windows load it.
pub fn install_module(tx: &mut Tx, dll: &str) -> Result<()> {
    let class = format!(r"{CLASSES}\{CLSID}");
    let server = format!(r"{class}\InprocServer32");
    tx.ensure_key(&server)?;
    tx.write(&class, "", &Value::sz("SimpleEQ"))?;
    tx.write(&server, "", &Value::sz(dll))?;
    tx.write(&server, "ThreadingModel", &Value::sz("Both"))?;

    let info = format!(r"{APOS}\{CLSID}");
    tx.ensure_key(&info)?;
    for (name, value) in [
        ("FriendlyName", Value::sz("SimpleEQ")),
        ("Copyright", Value::sz("SimpleEQ contributors")),
        ("MajorVersion", Value::dword(1)),
        ("MinorVersion", Value::dword(0)),
        ("Flags", Value::dword(15)),
        ("MinInputConnections", Value::dword(1)),
        ("MaxInputConnections", Value::dword(1)),
        ("MinOutputConnections", Value::dword(1)),
        ("MaxOutputConnections", Value::dword(1)),
        ("MaxInstances", Value::dword(u32::MAX)),
        ("NumAPOInterfaces", Value::dword(1)),
        ("APOInterface0", Value::sz("{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}")),
    ] {
        tx.write(&info, name, &value)?;
    }

    // Without this switch Windows loads only effects signed by Microsoft.
    tx.ensure_key(SIMPLEEQ)?;
    let now = tx.reg.read(AUDIO, UNPROTECTED)?;
    if now.as_ref().and_then(Value::as_dword) != Some(1) {
        tx.write(SIMPLEEQ, "SetUnprotected", &Value::dword(1))?;
        if let Some(old) = &now {
            tx.write(SIMPLEEQ, UNPROTECTED, old)?;
        }
        tx.write(AUDIO, UNPROTECTED, &Value::dword(1))?;
    }
    Ok(())
}

pub fn uninstall_everything(tx: &mut Tx) -> Result<()> {
    let mut devices = tx.reg.subkeys(BACKUP)?;
    for d in tx.reg.subkeys(RENDER)?.into_iter().chain(tx.reg.subkeys(CAPTURE)?) {
        if !devices.iter().any(|b| b.eq_ignore_ascii_case(&d)) && is_installed_on(tx.reg, &d)? {
            devices.push(d);
        }
    }
    for d in devices {
        uninstall_device(tx, &d)?;
    }
    // Only if SimpleEQ switched it on, and nobody else needs it by now.
    if tx.reg.read(SIMPLEEQ, "SetUnprotected")?.is_some() && !tx.reg.key_exists(OTHER_EQ)? {
        let old = tx.reg.read(SIMPLEEQ, UNPROTECTED)?;
        tx.put_back(AUDIO, UNPROTECTED, &old)?;
    }
    tx.delete_tree(&format!(r"{APOS}\{CLSID}"))?;
    tx.delete_tree(&format!(r"{CLASSES}\{CLSID}"))?;
    tx.delete_tree(SIMPLEEQ)
}

#[cfg(test)]
mod tests {
    use super::fake::Fake;
    use super::*;

    const DEV: &str = "{11111111-2222-3333-4444-555555555555}";
    const WM_LFX: &str = "{C9453E73-8C5C-4463-9984-AF8BAB2F5447}";
    const WM_GFX: &str = "{13AB3EBD-137E-4903-9D89-60BE8277FD17}";
    const OTHER: &str = "{0123ABCD-FCAC-4FF4-B36D-419E924A6D79}";
    const MIC: &str = "{66666666-7777-8888-9999-aaaaaaaaaaaa}";

    fn fx_key(device: &str) -> String {
        format!(r"{RENDER}\{device}\FxProperties")
    }
    fn mic_key() -> String {
        format!(r"{CAPTURE}\{MIC}\FxProperties")
    }

    /// The registry as it really looks on a machine with Microsoft's stock effects.
    fn machine() -> Fake {
        let mut r = Fake::default();
        let k = fx_key(DEV);
        r.set(&k, &fx(3), Value::sz("{5860E1C5-F95C-4a7a-8EC8-8AEF24F379A1}"));
        r.set(&k, &fx(STREAM), Value::sz(WM_LFX));
        r.set(&k, &fx(MODE), Value::sz(WM_GFX));
        r.set(&k, &modes(STREAM), Value::multi(&[DEFAULT_MODE]));
        r.set(AUDIO, UNPROTECTED, Value::dword(1));
        r.set(CLASSES, "", Value::sz(""));
        r.set(&format!(r"{APOS}\{WM_LFX}"), "Copyright", Value::sz("Copyright Microsoft"));
        r.set(&format!(r"{APOS}\{WM_GFX}"), "Copyright", Value::sz("Copyright Microsoft"));
        r.set(&format!(r"{APOS}\{OTHER_EQ_PRE}"), "FriendlyName", Value::sz("EqualizerAPO"));
        r.set(&format!(r"{APOS}\{OTHER}"), "FriendlyName", Value::sz("Vendor"));
        r
    }

    fn install(r: &mut Fake) -> Result<()> {
        Tx::run(r, |tx| {
            install_module(tx, r"C:\Program Files\SimpleEQ\simpleeq_apo.dll")?;
            install_device(tx, DEV, Stage::Endpoint)
        })
    }
    fn uninstall_all(r: &mut Fake) -> Result<()> {
        Tx::run(r, uninstall_everything)
    }
    fn get(r: &Fake, name: &str) -> Vec<String> {
        r.read(&fx_key(DEV), name).unwrap().map_or(vec![], |v| v.strings())
    }

    /// Every starting state has to come back bit for bit.
    fn variants() -> Vec<(&'static str, Fake)> {
        let k = fx_key(DEV);
        let plain = machine();
        let mut single = machine();
        single.set(&k, &fx(ENDPOINT), Value::sz(OTHER));
        let mut list = machine();
        list.set(&k, &fx(ENDPOINT_LIST), Value::multi(&[OTHER, WM_GFX]));
        let mut legacy = machine();
        let values = &mut legacy.keys.get_mut(&k.to_lowercase()).unwrap().1;
        values.clear();
        legacy.set(&k, &fx(PRE_MIX), Value::sz(WM_LFX));
        legacy.set(&k, &fx(POST_MIX), Value::sz(WM_GFX));
        let mut off = machine();
        off.set(&k, DISABLE_FX, Value::dword(1));
        let mut odd = machine();
        // Unusual but legal bytes: no terminator, and a "no effect" class.
        odd.set(&k, &fx(ENDPOINT), Value { kind: SZ, data: Value::sz(NO_CLASS).data[..76].to_vec() });
        let mut protected = machine();
        protected.set(AUDIO, UNPROTECTED, Value::dword(0));
        let mut bare = machine();
        bare.keys.remove(&k.to_lowercase());
        let mut no_flag = machine();
        no_flag.keys.get_mut(&AUDIO.to_lowercase()).unwrap().1.clear();
        vec![
            ("plain", plain),
            ("single", single),
            ("list", list),
            ("legacy", legacy),
            ("off", off),
            ("odd", odd),
            ("protected", protected),
            ("bare", bare),
            ("no_flag", no_flag),
        ]
    }

    #[test]
    fn uninstall_restores_exactly_even_after_two_installs() {
        for (name, before) in variants() {
            let mut r = before.clone();
            install(&mut r).unwrap();
            assert!(is_installed_on(&r, DEV).unwrap(), "{name}");
            assert_eq!(r.read(AUDIO, UNPROTECTED).unwrap(), Some(Value::dword(1)), "{name}");
            let once = r.clone();
            install(&mut r).unwrap();
            assert_eq!(r, once, "{name}: a second install changes nothing");
            uninstall_all(&mut r).unwrap();
            assert_eq!(r, before, "{name}");
        }
    }

    #[test]
    fn failure_at_any_step_rolls_back() {
        for (name, before) in variants() {
            for step in 0.. {
                let mut r = before.clone();
                r.fail_after = Some(step);
                if install(&mut r).is_ok() {
                    assert!(step > 15, "{name}");
                    break;
                }
                assert_eq!(r, before, "{name}: install failed at step {step}");
            }
            let mut installed = before.clone();
            install(&mut installed).unwrap();
            for step in 0.. {
                let mut r = installed.clone();
                r.fail_after = Some(step);
                if uninstall_all(&mut r).is_ok() {
                    break;
                }
                assert_eq!(r, installed, "{name}: uninstall failed at step {step}");
            }
        }
    }

    #[test]
    fn existing_effects_keep_working() {
        let all = variants();
        let after = |name: &str| {
            let mut r = all.iter().find(|v| v.0 == name).unwrap().1.clone();
            install(&mut r).unwrap();
            r
        };
        let r = after("plain");
        assert_eq!(get(&r, &fx(STREAM)), [WM_LFX]);
        assert_eq!(get(&r, &fx(MODE)), [WM_GFX]);
        assert_eq!(get(&r, &fx(ENDPOINT)), [CLSID]);
        assert_eq!(get(&r, &modes(ENDPOINT)), [DEFAULT_MODE]);

        let r = after("single");
        assert_eq!(get(&r, &fx(ENDPOINT)), [OTHER], "their entry is not touched");
        assert_eq!(get(&r, &fx(ENDPOINT_LIST)), [OTHER, CLSID]);
        assert_eq!(get(&after("list"), &fx(ENDPOINT_LIST)), [OTHER, WM_GFX, CLSID]);

        let r = after("legacy");
        assert_eq!(get(&r, &fx(STREAM)), [WM_LFX]);
        assert_eq!(get(&r, &fx(MODE)), [WM_GFX]);
        assert_eq!(after("off").read(&fx_key(DEV), DISABLE_FX).unwrap(), Some(Value::dword(0)));
    }

    #[test]
    fn changes_made_by_others_survive() {
        let mut r = machine();
        r.set(&fx_key(DEV), &fx(ENDPOINT_LIST), Value::multi(&[WM_GFX]));
        install(&mut r).unwrap();
        // Another program adds itself after us, and another equalizer appears.
        r.set(&fx_key(DEV), &fx(ENDPOINT_LIST), Value::multi(&[WM_GFX, CLSID, OTHER]));
        Tx::run(&mut r, |tx| uninstall_device(tx, DEV)).unwrap();
        assert_eq!(get(&r, &fx(ENDPOINT_LIST)), [WM_GFX, OTHER]);

        let mut r = machine();
        r.set(AUDIO, UNPROTECTED, Value::dword(0));
        install(&mut r).unwrap();
        r.set(OTHER_EQ, "InstallPath", Value::sz("x"));
        uninstall_all(&mut r).unwrap();
        assert_eq!(r.read(AUDIO, UNPROTECTED).unwrap(), Some(Value::dword(1)), "still needed there");
    }

    #[test]
    fn a_driver_reset_makes_a_fresh_backup() {
        let mut r = machine();
        install(&mut r).unwrap();
        // The driver update throws our entries away and brings its own effect.
        let k = fx_key(DEV);
        r.keys.get_mut(&k.to_lowercase()).unwrap().1.clear();
        r.set(&k, &fx(ENDPOINT), Value::sz(OTHER));
        let reset = r.keys[&k.to_lowercase()].clone();
        assert!(!is_installed_on(&r, DEV).unwrap());
        install(&mut r).unwrap();
        uninstall_all(&mut r).unwrap();
        assert_eq!(r.keys[&k.to_lowercase()], reset);
    }

    #[test]
    fn other_effects_are_named() {
        let mut r = machine();
        assert_eq!(other_effect(&r, DEV).unwrap(), None);
        install(&mut r).unwrap();
        assert_eq!(other_effect(&r, DEV).unwrap(), None, "SimpleEQ is not a stranger");
        r.set(&fx_key(DEV), &fx(MODE), Value::sz(OTHER));
        assert_eq!(other_effect(&r, DEV).unwrap().as_deref(), Some("Vendor"));
        r.set(&fx_key(DEV), &fx(MODE), Value::sz(OTHER_EQ_PRE));
        assert_eq!(other_effect(&r, DEV).unwrap().as_deref(), Some(OTHER_EQUALIZER));
    }

    /// A microphone with another equalizer on it, the way its own installer leaves it.
    fn mic_with_equalizer_apo(child: &str) -> Fake {
        let mut r = machine();
        r.set(&mic_key(), &fx(PRE_MIX), Value::sz(OTHER_EQ_PRE));
        r.set(&format!(r"{OTHER_EQ}\Child APOs\{MIC}"), "PreMixChild", Value::sz(child));
        r
    }

    #[test]
    fn a_microphone_is_taken_over_and_given_back() {
        for child in ["", WM_LFX] {
            for stage in Stage::ALL {
                let before = mic_with_equalizer_apo(child);
                let mut r = before.clone();
                let go = |r: &mut Fake| {
                    Tx::run(r, |tx| {
                        install_module(tx, "x.dll")?;
                        install_device(tx, MIC, stage)
                    })
                    .unwrap()
                };
                go(&mut r);
                assert_eq!(stage_of(&r, MIC).unwrap(), Some(stage));
                assert_eq!(other_effect(&r, MIC).unwrap(), None, "the other equalizer is out of the way");
                let all: Vec<String> = STAGES.iter().flat_map(|p| classes(&r, &mic_key(), *p).unwrap()).collect();
                assert_eq!(all.contains(&WM_LFX.to_string()), !child.is_empty(), "its child effect is back");
                let once = r.clone();
                go(&mut r);
                assert_eq!(r, once);
                uninstall_all(&mut r).unwrap();
                assert_eq!(r, before, "{stage:?}");
            }
        }
    }

    #[test]
    fn moving_to_another_stage_keeps_the_original_backup() {
        let before = mic_with_equalizer_apo("");
        let mut r = before.clone();
        Tx::run(&mut r, |tx| {
            install_device(tx, MIC, Stage::Endpoint)?;
            uninstall_device(tx, MIC)?;
            install_device(tx, MIC, Stage::Mode)
        })
        .unwrap();
        assert_eq!(stage_of(&r, MIC).unwrap(), Some(Stage::Mode));
        // A later update of the module must not move it back.
        Tx::run(&mut r, |tx| install_device(tx, MIC, Stage::Endpoint)).unwrap();
        assert_eq!(stage_of(&r, MIC).unwrap(), Some(Stage::Mode));
        uninstall_all(&mut r).unwrap();
        assert_eq!(r, before);
    }
}
