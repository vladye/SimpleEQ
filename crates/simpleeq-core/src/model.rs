//! What the user edits, and what gets saved to disk.

use crate::biquad::{Coeffs, FilterKind};
use crate::bus::{Kind, RtBand, RtParams};
use crate::{MAX_BANDS, db_to_gain};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const GAIN_RANGE_DB: f32 = 30.0;
pub const MIN_FREQ: f32 = 10.0;
pub const MAX_FREQ: f32 = 22_000.0;
pub const MIN_Q: f32 = 0.1;
pub const MAX_Q: f32 = 30.0;
/// `Band::channels` value that means every channel.
pub const ALL_CHANNELS: u32 = u32::MAX;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    /// Stable place of the band in the engine (0..MAX_BANDS), unique in a profile.
    pub slot: u32,
    pub kind: FilterKind,
    pub enabled: bool,
    pub freq: f32,
    pub gain_db: f32,
    pub q: f32,
    /// Bit mask: bit 0 left, bit 1 right and so on.
    #[serde(default = "all_channels")]
    pub channels: u32,
}

fn all_channels() -> u32 {
    ALL_CHANNELS
}

impl Band {
    pub fn coeffs(&self, sample_rate: f64) -> Coeffs {
        Coeffs::design(self.kind, sample_rate, self.freq as f64, self.gain_db as f64, self.q as f64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginFormat {
    Vst2,
    Vst3,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginEntry {
    /// Unique in a profile; ties the entry to its running instance.
    pub id: u64,
    pub format: PluginFormat,
    pub path: String,
    /// VST3 class id as 32 hex digits. Empty for VST2.
    #[serde(default)]
    pub class_id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    pub enabled: bool,
    /// Plugin settings as the plugin itself saved them.
    #[serde(default, serialize_with = "to_hex", deserialize_with = "from_hex")]
    pub state: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub preamp_db: f32,
    /// Lower the level just enough that the curve cannot clip.
    pub auto_preamp: bool,
    pub limiter: bool,
    pub bands: Vec<Band>,
    #[serde(default)]
    pub plugins: Vec<PluginEntry>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "SimpleEQ".into(),
            preamp_db: 0.0,
            auto_preamp: true,
            limiter: true,
            bands: Vec::new(),
            plugins: Vec::new(),
        }
    }
}

impl Profile {
    /// Adds a band in a free engine slot. `None` when all slots are taken.
    pub fn add_band(&mut self, kind: FilterKind, freq: f32, gain_db: f32, q: f32) -> Option<u32> {
        let slot = (0..MAX_BANDS as u32).find(|s| self.bands.iter().all(|b| b.slot != *s))?;
        self.bands.push(Band { slot, kind, enabled: true, freq, gain_db, q, channels: ALL_CHANNELS });
        Some(slot)
    }

    /// Combined level change of all bands for `channel`, without the preamp.
    pub fn response_db(&self, sample_rate: f64, freq: f64, channel: u32) -> f64 {
        self.bands
            .iter()
            .filter(|b| b.enabled && b.channels & (1 << channel) != 0)
            .map(|b| b.coeffs(sample_rate).response_db(sample_rate, freq))
            .sum()
    }

    /// Highest point of the curve in dB, never below zero.
    pub fn peak_db(&self, sample_rate: f64) -> f32 {
        let mut peak = 0f64;
        for ch in 0..2 {
            let coeffs: Vec<Coeffs> = self
                .bands
                .iter()
                .filter(|b| b.enabled && b.channels & (1 << ch) != 0)
                .map(|b| b.coeffs(sample_rate))
                .collect();
            let grid = (0..=512).map(|i| 10.0 * 2200f64.powf(i as f64 / 512.0));
            let centres = self.bands.iter().map(|b| b.freq as f64);
            for f in grid.chain(centres) {
                if f < sample_rate / 2.0 {
                    peak = peak.max(coeffs.iter().map(|c| c.response_db(sample_rate, f)).sum());
                }
            }
        }
        peak as f32
    }

    /// Preamp that is really applied, with the automatic part included.
    pub fn effective_preamp_db(&self) -> f32 {
        if self.auto_preamp { self.preamp_db - self.peak_db(48_000.0) } else { self.preamp_db }
    }

    pub fn to_rt(&self, enabled: bool) -> RtParams {
        let mut p = RtParams {
            enabled: enabled as u32,
            preamp: db_to_gain(self.effective_preamp_db()),
            limiter: self.limiter as u32,
            plugins: (enabled && self.plugins.iter().any(|p| p.enabled)) as u32,
            ..Default::default()
        };
        for b in &self.bands {
            if let Some(rt) = p.bands.get_mut(b.slot as usize) {
                *rt = RtBand {
                    enabled: b.enabled as u32,
                    kind: b.kind as u32,
                    freq: b.freq,
                    gain_db: b.gain_db,
                    q: b.q,
                    channels: b.channels,
                };
            }
        }
        p
    }

    /// Repairs values from hand-edited or foreign files.
    pub fn sanitize(&mut self) {
        let fix = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        self.preamp_db = fix(self.preamp_db, -GAIN_RANGE_DB, GAIN_RANGE_DB, 0.0);
        self.bands.truncate(MAX_BANDS);
        let mut used = [false; MAX_BANDS];
        for b in &mut self.bands {
            b.freq = fix(b.freq, MIN_FREQ, MAX_FREQ, 1_000.0);
            b.gain_db = fix(b.gain_db, -GAIN_RANGE_DB, GAIN_RANGE_DB, 0.0);
            b.q = fix(b.q, MIN_Q, MAX_Q, 0.707);
            if used.get(b.slot as usize).copied().unwrap_or(true) {
                b.slot = used.iter().position(|u| !u).unwrap_or(0) as u32;
            }
            used[b.slot as usize] = true;
        }
    }
}

/// Everything for one kind of sound: all output devices, or all microphones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub enabled: bool,
    pub active: usize,
    pub profiles: Vec<Profile>,
}

impl Default for Target {
    fn default() -> Self {
        Self { enabled: true, active: 0, profiles: vec![Profile::default()] }
    }
}

impl Target {
    pub fn profile(&self) -> &Profile {
        &self.profiles[self.active]
    }

    pub fn profile_mut(&mut self) -> &mut Profile {
        &mut self.profiles[self.active]
    }

    pub fn to_rt(&self) -> RtParams {
        self.profile().to_rt(self.enabled)
    }

    fn sanitize(&mut self) {
        if self.profiles.is_empty() {
            self.profiles.push(Profile::default());
        }
        self.active = self.active.min(self.profiles.len() - 1);
        self.profiles.iter_mut().for_each(Profile::sanitize);
    }
}

/// The whole saved state of SimpleEQ. `settings[Kind::Input]` is the microphone part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub version: u32,
    /// Flattened, because the first version knew only outputs.
    #[serde(flatten)]
    pub output: Target,
    #[serde(default)]
    pub input: Target,
    /// Where to look for plugins. Chosen by the user, nothing else is searched.
    #[serde(default)]
    pub plugin_folders: Vec<String>,
    /// "uk", "en", "ru" or empty for the Windows language.
    #[serde(default)]
    pub language: String,
    /// Name of the colour theme, empty for the default one.
    #[serde(default)]
    pub theme: String,
    /// One block of extra time for slow plugins, see `RtParams::buffered`.
    #[serde(default)]
    pub plugin_buffer: bool,
    /// Ask GitHub once a day whether there is a newer version.
    #[serde(default = "yes")]
    pub check_updates: bool,
    /// Endpoints of sound and microphone that the plugins and the graph work on. Empty for the
    /// one that Windows uses by default.
    #[serde(default)]
    pub follow: [String; 2],
    /// Profiles that belong to devices: endpoint, tab, name of the profile. A plain list of texts,
    /// because richer types change the compiled module, and then Windows asks for permission.
    #[serde(default)]
    pub device_profiles: Vec<String>,
    /// Take noise out of the microphone.
    #[serde(default)]
    pub denoise: bool,
    /// How much of the noise goes, and how quiet it gets between words, from 0 to 1.
    #[serde(default = "most")]
    pub denoise_strength: f32,
    #[serde(default)]
    pub denoise_gate: f32,
    /// The three values above for each microphone, in the form of `device_profiles`.
    #[serde(default)]
    pub device_noise: Vec<String>,
    /// The built-in effects that are not as they come: name, switch and sliders of each.
    #[serde(default)]
    pub effects: Vec<String>,
    /// The same for each device, in the form of `device_profiles`, with a `;` between them.
    #[serde(default)]
    pub device_effects: Vec<String>,
}

fn yes() -> bool {
    true
}

fn most() -> f32 {
    0.8
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 2,
            output: Target::default(),
            input: Target::default(),
            plugin_folders: Vec::new(),
            language: String::new(),
            theme: String::new(),
            plugin_buffer: false,
            check_updates: true,
            follow: Default::default(),
            device_profiles: Default::default(),
            denoise: false,
            denoise_strength: most(),
            denoise_gate: 0.0,
            device_noise: Default::default(),
            effects: Default::default(),
            device_effects: Default::default(),
        }
    }
}

impl std::ops::Index<Kind> for Settings {
    type Output = Target;
    fn index(&self, kind: Kind) -> &Target {
        match kind {
            Kind::Output => &self.output,
            Kind::Input => &self.input,
        }
    }
}

impl std::ops::IndexMut<Kind> for Settings {
    fn index_mut(&mut self, kind: Kind) -> &mut Target {
        match kind {
            Kind::Output => &mut self.output,
            Kind::Input => &mut self.input,
        }
    }
}

impl Settings {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let mut s: Settings = serde_json::from_str(text).map_err(|e| e.to_string())?;
        s.output.sanitize();
        s.input.sanitize();
        Ok(s)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("settings always serialize")
    }

    /// Plugin entries of every profile, music and microphone alike.
    pub fn all_plugins_mut(&mut self) -> impl Iterator<Item = &mut PluginEntry> {
        self.output.profiles.iter_mut().chain(&mut self.input.profiles).flat_map(|p| &mut p.plugins)
    }
}
fn to_hex<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    s.serialize_str(&out)
}

fn from_hex<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let text = String::deserialize(d)?;
    let nibble = |c: u8| (c as char).to_digit(16).map(|v| v as u8);
    text.as_bytes()
        .chunks(2)
        .map(|p| Some(nibble(p[0])? << 4 | nibble(*p.get(1)?)?))
        .collect::<Option<Vec<u8>>>()
        .ok_or_else(|| serde::de::Error::custom("bad plugin state"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip() {
        let mut s = Settings::default();
        s.output.profile_mut().add_band(FilterKind::Peak, 100.0, 3.0, 1.0);
        s.output.profile_mut().plugins.push(PluginEntry {
            id: 7,
            format: PluginFormat::Vst3,
            path: "C:\\x.vst3".into(),
            class_id: "00".repeat(16),
            name: "РўРµСЃС‚".into(),
            vendor: String::new(),
            enabled: true,
            state: vec![0, 255, 16],
        });
        assert_eq!(Settings::from_json(&s.to_json()).unwrap(), s);
    }

    #[test]
    fn first_version_files_still_open() {
        let old = r#"{"version":1,"enabled":false,"active":7,"profiles":[{"name":"Старий","preamp_db":-2.0,
            "auto_preamp":true,"limiter":true,"bands":[]}]}"#;
        let s = Settings::from_json(old).unwrap();
        assert_eq!((s.output.profile().name.as_str(), s.output.enabled), ("Старий", false));
        assert_eq!(s.input, Target::default());
    }

    #[test]
    fn broken_values_are_repaired() {
        let mut p = Profile::default();
        for _ in 0..3 {
            p.add_band(FilterKind::Peak, 1e9, 900.0, -4.0);
        }
        p.bands[1].slot = 0;
        p.bands[2].slot = 999;
        p.sanitize();
        let mut slots: Vec<u32> = p.bands.iter().map(|b| b.slot).collect();
        slots.sort();
        slots.dedup();
        assert_eq!(slots.len(), 3);
        assert!(p.bands.iter().all(|b| b.freq <= MAX_FREQ && b.gain_db <= 30.0 && b.q >= MIN_Q));
    }

    #[test]
    fn auto_preamp_cancels_the_boost() {
        let mut p = Profile::default();
        p.add_band(FilterKind::Peak, 60.0, 8.0, 1.0);
        assert!((p.effective_preamp_db() + 8.0).abs() < 0.05);
        p.auto_preamp = false;
        assert_eq!(p.effective_preamp_db(), 0.0);
    }
}
