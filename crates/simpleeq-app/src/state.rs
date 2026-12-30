//! Everything SimpleEQ knows and does, without a window: settings, undo, devices, plugins, updates.
//! The window shows this and calls it.

use crate::audio::{Audio, BusRef, now_ms};
use crate::graph::{self, Graph};
use crate::headphones::{self, Headphone};
use crate::i18n::{self, num, t};
use crate::plugins::{self, Rack, ScanState};
use crate::update::{self, Install, Release, Trouble, Updates};
use crate::{presets, setup};
use simpleeq_core::biquad::FilterKind;
use simpleeq_core::bus::{Kind, RtParams, Slot};
use simpleeq_core::model::{GAIN_RANGE_DB, PluginEntry, PluginFormat, Profile, Settings, Target};
use simpleeq_core::{apo_text, gain_to_db};
use simpleeq_host::PluginInfo;
use simpleeq_setup::{Device, Listener, Player, State, Watch};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// What the side panel shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    Main,
    Picker,
    Headphones,
    Devices,
}

/// How a line of text is meant; the window picks the colour.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Normal,
    Quiet,
    Good,
    Warn,
}

pub struct Toast {
    pub text: String,
    pub bad: bool,
    until: Instant,
}

/// A line of the device menu. An empty `id` stands for the default device of Windows.
pub struct DeviceChoice {
    pub id: String,
    pub name: String,
    pub below: String,
    pub on: bool,
}

/// A line of the page where devices are connected.
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub below: String,
    pub tone: Tone,
    pub on: bool,
}

/// What a bar over the graph has to say.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Banner {
    Outdated,
    NotConnected,
    Off,
}

/// What somebody wants from a plugin.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Job {
    /// Open its window, or close it.
    Editor,
    Retry,
    Reset,
}

/// State of the running plugins of one kind of sound.
#[derive(Default)]
struct Chain {
    errors: HashMap<u64, String>,
    with_editor: HashSet<u64>,
    open: usize,
    active: bool,
    latency: usize,
}

/// Work that has to be done while nothing of the window is borrowed: plugins may handle window
/// messages at any time, also those of SimpleEQ's own window.
pub struct PluginWork {
    racks: [Rack; 2],
    wanted: [Vec<PluginEntry>; 2],
    rates: [u32; 2],
    jobs: Vec<(Kind, u64, Job)>,
    audio: Rc<Audio>,
    failed: Option<String>,
}

impl PluginWork {
    /// The end: no plugin gets sound any more.
    pub fn stop(&mut self) {
        self.wanted = Default::default();
        self.jobs.clear();
    }

    pub fn run(&mut self) {
        for (kind, id, job) in std::mem::take(&mut self.jobs) {
            let rack = &mut self.racks[kind.i()];
            match job {
                Job::Retry => rack.retry(id),
                Job::Reset => rack.reset(id, &self.audio),
                Job::Editor => {
                    let Some(p) = rack.get(id) else { continue };
                    if p.editor_open() {
                        p.close_editor();
                    } else if let Err(e) = p.open_editor(&format!("{} · SimpleEQ", p.info().name.clone())) {
                        self.failed = Some(e);
                    }
                }
            }
        }
        for kind in Kind::ALL {
            let k = kind.i();
            self.racks[k].sync(&self.wanted[k], self.rates[k], &self.audio);
            self.racks[k].idle();
        }
    }
}

pub struct SimpleEq {
    /// What is on screen: music or microphone.
    pub kind: Kind,
    /// The settings page covers both.
    pub settings_open: bool,
    pub settings: Settings,
    /// The one in use now: it may change in the settings, but also by undo.
    language: String,
    committed: Settings,
    changed_at: Option<Instant>,
    undo: Vec<Settings>,
    redo: Vec<Settings>,

    audio: Rc<Audio>,
    racks: [Rack; 2],
    /// What the window shows of the plugins.
    chain: [Chain; 2],
    jobs: Vec<(Kind, u64, Job)>,
    /// The plugins are at work and cannot be asked for their settings.
    racks_away: bool,
    save_later: bool,
    pub graph: Graph,
    pace: graph::Pace,
    sent: [Option<RtParams>; 2],
    /// Settings in the form the module needs, with what they were made from.
    ready: [Option<(Target, RtParams)>; 2],
    sent_to: Option<Arc<BusRef>>,
    /// Shown levels before and after SimpleEQ, left and right, in dB.
    pub meters: [[f32; 2]; 2],

    pub side: Side,
    scan: Option<Arc<ScanState>>,
    /// Plugin folders that Windows programs commonly use, once somebody has to be told.
    usual_folders: Option<Vec<PathBuf>>,
    /// Text in the search field of a side page.
    pub search: String,
    pub devices: Option<Result<Vec<Device>, String>>,
    /// The module in the system is from another version of SimpleEQ.
    outdated: bool,
    /// Keeps the microphone running while its page is open, so the levels move.
    listener: Option<(String, Listener)>,
    watch: Option<Watch>,
    /// Device of each kind that the shown profile belongs to.
    at_device: [Option<String>; 2],
    /// The user listens to their own microphone.
    hearing: bool,
    /// Whether they hear it after SimpleEQ, or before.
    hear_after: Arc<AtomicBool>,
    hear_volume: Arc<AtomicU32>,
    player: Option<(Player, Instant)>,
    picked: BTreeSet<String>,
    job: Option<Receiver<Result<(), String>>>,
    pub toast: Option<Toast>,
    pub updates: Updates,
    /// The new version has been mentioned once.
    announced: bool,
    /// The popup with the changes is open.
    pub news_open: bool,
    /// It has opened by itself once for the new version.
    news_seen: bool,
    /// It tells that this version has just come in place of an older one.
    updated: bool,

    file: Option<PathBuf>,
    editors: usize,
    /// Per kind: the graph shows the sound before and after SimpleEQ.
    pub compare: [bool; 2],
    autostart: bool,
    pub demo: bool,
    pub quitting: bool,
}

/// How loud the user hears the microphone, in dB, is kept in a list the settings have for such lines: a
/// value of its own would change the module inside Windows, which then asks for permission.
const LISTENING: &str = "listening";
/// Quietest and loudest. The quietest is silence.
pub const HEAR_DB: (f32, f32) = (-24.0, 24.0);

/// 0 is as loud as the microphone is.
fn listening(list: &[String]) -> f32 {
    let line = list.iter().find_map(|l| l.strip_prefix(LISTENING)?.trim().parse::<f32>().ok());
    line.filter(|v| v.is_finite()).unwrap_or(0.0).clamp(HEAR_DB.0, HEAR_DB.1)
}

fn set_listening(list: &mut Vec<String>, db: f32) {
    list.retain(|l| !l.starts_with(LISTENING));
    // A little to each side of the middle still is the middle.
    let db = if db.abs() < 1.5 { 0.0 } else { db.round().clamp(HEAR_DB.0, HEAR_DB.1) };
    if db != 0.0 {
        list.push(format!("{LISTENING} {db:.0}"));
    }
}

fn data_dir() -> PathBuf {
    // The audio service reads the same file, so it cannot live in the user's profile.
    PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into())).join("SimpleEQ")
}

/// Written into the settings, so that a later version can tell how to read them.
const SETTINGS: u32 = 3;

fn starter() -> Settings {
    let target = |kind| Target { profiles: vec![presets::first(kind)], ..Default::default() };
    let (output, input) = (target(Kind::Output), target(Kind::Input));
    Settings { version: SETTINGS, output, input, ..Default::default() }
}

/// What a list in the settings remembers for a device: each entry is its endpoint, a tab and the rest.
fn remembered<'a>(list: &'a [String], device: &str) -> Option<&'a str> {
    list.iter().find_map(|e| e.split_once('\t').filter(|e| e.0 == device)).map(|e| e.1)
}

fn remember(list: &mut Vec<String>, device: &str, what: &str) {
    if remembered(list, device) != Some(what) {
        list.retain(|e| e.split_once('\t').is_none_or(|e| e.0 != device));
        list.push(format!("{device}\t{what}"));
    }
}

/// Two switches that older versions had. The clipping guard is always on now, and a microphone needs
/// no headroom. For speakers it stays as it was: turning it on again would make them quieter.
fn without_switches(s: &mut Settings) {
    for kind in Kind::ALL {
        for p in &mut s[kind].profiles {
            p.limiter = true;
            p.auto_preamp &= kind == Kind::Output;
        }
    }
}

fn demo_settings(view: &str) -> Settings {
    use FilterKind::*;
    let mut s = starter();
    s.plugin_folders.extend(std::env::var("SIMPLEEQ_DEMO_PLUGINS"));
    if cfg!(test) && view == "picker" {
        s.plugin_folders.push("C:\\Plugins".into());
    }
    s.language = std::env::var("SIMPLEEQ_DEMO_LANGUAGE").unwrap_or_default();
    s.theme = std::env::var("SIMPLEEQ_DEMO_THEME").unwrap_or_default();
    if view == "empty" {
        return s;
    }
    for kind in Kind::ALL {
        s[kind].profiles.extend(presets::ready(kind).iter().take(4).map(|p| p.profile(kind)));
    }
    s.input.active = 2;
    let p = s.output.profile_mut();
    for (k, f, g, q) in [
        (LowShelf, 85.0, 5.5, 0.7),
        (Peak, 240.0, -3.0, 1.1),
        (Peak, 1_150.0, 1.8, 0.8),
        (Peak, 3_400.0, -4.2, 2.6),
        (HighShelf, 9_500.0, 3.6, 0.7),
    ] {
        p.add_band(k, f, g, q);
    }
    s
}

fn later(seconds: u64) -> Instant {
    Instant::now() + Duration::from_secs(seconds)
}

/// The classic graphic equalizer: one dial per octave.
fn ten_bands(p: &mut Profile) {
    for i in 0..10 {
        p.add_band(FilterKind::Peak, 31.25 * 2f32.powi(i), 0.0, 1.41);
    }
}

pub fn format_name(f: PluginFormat) -> &'static str {
    if f == PluginFormat::Vst2 { "VST2" } else { "VST3" }
}

/// "SimpleEQ 1.1.0 is out".
pub fn is_out(r: &Release) -> String {
    t("Вийшов SimpleEQ {}", "SimpleEQ {} is out", "Вышел SimpleEQ {}").replace("{}", &r.name())
}

pub fn trouble_text(trouble: &Trouble) -> &'static str {
    match trouble {
        Trouble::Download => t(
            "Не вдалося завантажити. Перевір інтернет і спробуй ще раз.",
            "The download did not work. Check your internet connection and try again.",
            "Не удалось скачать. Проверь интернет и попробуй ещё раз.",
        ),
        Trouble::Damaged => t(
            "Файл завантажився пошкодженим, тому нічого не змінено. Спробуй ще раз.",
            "The file arrived damaged, so nothing was changed. Try again.",
            "Файл скачался повреждённым, поэтому ничего не изменено. Попробуй ещё раз.",
        ),
        Trouble::Folder => t(
            "SimpleEQ не може змінити файл у своїй папці. Завантаж нову версію з GitHub.",
            "SimpleEQ cannot change the file in its folder. Download the new version from GitHub.",
            "SimpleEQ не может изменить файл в своей папке. Скачай новую версию с GitHub.",
        ),
    }
}

/// Why the settings could not be used, and what became of their file.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Unreadable {
    /// It was damaged and has another name now: it may still hold the user's work.
    SetAside,
    /// It is where it was, so nothing may be saved over it.
    StillThere,
}

impl Unreadable {
    fn text(self) -> &'static str {
        match self {
            Self::SetAside => t(
                "Файл налаштувань був пошкоджений. Його збережено як settings.broken.json",
                "The settings file was damaged. It is kept as settings.broken.json",
                "Файл настроек был повреждён. Он сохранён как settings.broken.json",
            ),
            Self::StillThere => t(
                "Не вдалося прочитати налаштування. Вийди з SimpleEQ і запусти його знову. До того часу нічого не зберігається, тож твої профілі цілі.",
                "The settings could not be read. Quit SimpleEQ and start it again. Until then nothing is saved, so your profiles are safe.",
                "Не удалось прочитать настройки. Выйди из SimpleEQ и запусти его снова. До этого ничего не сохраняется, так что твои профили целы.",
            ),
        }
    }
}

/// Reads the saved settings. Only when there is no file at all is this somebody new.
fn load(file: &Path) -> Result<Settings, Unreadable> {
    let mut tries = 0;
    let bytes = loop {
        match std::fs::read(file) {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(starter()),
            Err(_) if tries == 10 => return Err(Unreadable::StillThere),
            // A virus scanner or a backup may hold the file for a moment.
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
        tries += 1;
    };
    if let Some(settings) = std::str::from_utf8(&bytes).ok().and_then(|text| Settings::from_json(text).ok()) {
        return Ok(settings);
    }
    let aside = std::fs::rename(file, file.with_extension("broken.json"));
    Err(if aside.is_ok() { Unreadable::SetAside } else { Unreadable::StillThere })
}

/// Begins the line of an exported profile that keeps what plain filter lines cannot: the plugins and
/// how the gain is set. Other programs take it for a comment.
const OWN_LINE: &str = "# SimpleEQ profile: ";

impl SimpleEq {
    pub fn new(demo: bool, view: &str) -> Self {
        let mut file = (!demo).then(|| data_dir().join("settings.json"));
        let mut toast = None;
        let mut settings = match &file {
            Some(f) => match load(f) {
                Ok(settings) => settings,
                Err(trouble) => {
                    toast = Some(Toast { text: trouble.text().into(), bad: true, until: later(15) });
                    if trouble == Unreadable::StillThere {
                        file = None; // saving would replace the user's profiles
                    }
                    starter()
                }
            },
            None => demo_settings(view),
        };
        i18n::set_language(&settings.language);
        without_switches(&mut settings);

        let marker = (!demo).then(|| data_dir().join("loading-plugin.txt"));
        if marker.is_some() {
            let _ = std::fs::create_dir_all(data_dir());
        }
        let racks = Kind::ALL.map(|k| Rack::new(k, marker.clone()));
        if let Some(name) = racks[0].recover(&mut settings) {
            let what = t(
                "плагін минулого разу впав, тому його вимкнено",
                "crashed last time, so it is switched off",
                "плагин в прошлый раз упал, поэтому он выключен",
            );
            toast = Some(Toast { text: format!("{name}: {what}"), bad: true, until: later(10) });
        }

        let microphone = !demo || ["mic", "micchain", "micdevices", "compare", "hear", "off"].contains(&view);
        let mut m = Self {
            kind: if microphone { Kind::Input } else { Kind::Output },
            settings_open: ["settings", "news"].contains(&view),
            language: settings.language.clone(),
            committed: settings.clone(),
            settings,
            changed_at: None,
            undo: Vec::new(),
            redo: Vec::new(),
            audio: Rc::new(Audio::start(demo)),
            racks,
            chain: Default::default(),
            jobs: Vec::new(),
            racks_away: false,
            save_later: false,
            graph: Graph::new(),
            pace: graph::Pace::new(),
            sent: [None; 2],
            ready: [None, None],
            sent_to: None,
            meters: [[-90.0; 2]; 2],
            side: Side::Main,
            scan: None,
            usual_folders: None,
            search: String::new(),
            devices: None,
            outdated: false,
            listener: None,
            watch: (!demo).then(Watch::start),
            at_device: [None, None],
            hearing: view == "hear",
            hear_after: Arc::new(AtomicBool::new(true)),
            hear_volume: Arc::new(AtomicU32::new(1f32.to_bits())),
            player: None,
            picked: BTreeSet::new(),
            job: None,
            toast,
            updates: Updates::new(),
            announced: false,
            news_open: view == "news",
            news_seen: false,
            updated: false,
            file,
            editors: 0,
            compare: [false; 2],
            autostart: setup::autostart(),
            demo,
            quitting: false,
        };
        m.refresh_devices();
        if demo {
            m.prepare_demo(view);
        }
        m
    }

    fn prepare_demo(&mut self, view: &str) {
        if let Some(file) = std::env::var_os("SIMPLEEQ_DEMO_NEWS") {
            self.updates.pretend(&std::fs::read_to_string(file).unwrap_or_default());
        }
        let nth = |t: &Target, i: usize| t.profile().bands.get(i).map(|b| b.slot);
        match view {
            "devices" | "micdevices" => self.side = Side::Devices,
            "picker" | "folder" => self.open_picker(),
            "headphones" => self.open_headphones(),
            "main" => self.graph.selected = nth(&self.settings.output, 3),
            "off" => self.settings.input.enabled = false,
            "equalizer" => self.compare[0] = true,
            "chain" => self.demo_chain(),
            "ten" => {
                self.settings.output.profile_mut().bands.clear();
                ten_bands(self.settings.output.profile_mut());
            }
            "micchain" | "compare" => {
                self.demo_chain();
                self.settings.input.profile_mut().plugins.truncate(1);
                self.compare[1] = view == "compare";
                self.graph.selected = nth(&self.settings.input, 2);
            }
            _ => {}
        }
        self.committed = self.settings.clone();
    }

    /// Fills the chain with whatever the demo folder holds, plus one broken entry.
    fn demo_chain(&mut self) {
        let scan = plugins::scan(&self.settings.plugin_folders);
        while scan.busy() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let only = std::env::var("SIMPLEEQ_DEMO_PLUGINS").unwrap_or_default();
        let found = scan.found.lock().unwrap().clone();
        let mut list: Vec<_> = found.iter().filter(|p| p.path.starts_with(&only)).map(plugins::entry).collect();
        if let Some(mut lost) = list.first().cloned() {
            lost.id = plugins::new_id();
            lost.path = "C:\\gone.vst3".into();
            lost.name = t(
                "Дуже довга назва плагіна, якого вже немає",
                "A long name of a plugin that is gone",
                "Очень длинное название плагина, которого уже нет",
            )
            .into();
            list.push(lost);
        }
        self.settings[self.kind].profile_mut().plugins = list;
    }

    pub fn say(&mut self, text: impl Into<String>, bad: bool) {
        self.toast = Some(Toast { text: text.into(), bad, until: later(if bad { 8 } else { 4 }) });
    }

    pub fn profile(&self) -> &Profile {
        self.settings[self.kind].profile()
    }

    pub fn profile_mut(&mut self) -> &mut Profile {
        self.settings[self.kind].profile_mut()
    }

    /// Everything that has to go on whether or not anybody looks. `visible`: the window is open.
    /// `seen`: no other window hides it. `busy`: a button or a text field is in use, so an edit
    /// is not finished yet. Returns how long the next call can wait.
    pub fn tick(&mut self, visible: bool, seen: bool, busy: bool) -> Duration {
        if let Some(list) = self.watch.as_ref().and_then(Watch::news) {
            // Switches that were moved but not applied yet stay as they are.
            if self.side != Side::Devices && self.job.is_none() {
                self.picked = list.iter().filter(|d| d.installed).map(|d| d.id.clone()).collect();
            }
            self.devices = Some(Ok(list));
        }
        if !self.demo {
            self.follow_devices();
            for kind in Kind::ALL {
                self.audio.follow(kind, self.followed(kind).map(Device::full_name).unwrap_or_default());
            }
        }
        let looking = visible && !self.settings_open;
        self.listen(looking && self.kind == Kind::Input);
        self.hear(looking);
        self.send();
        self.track_changes(busy);
        if self.language != self.settings.language {
            self.language.clone_from(&self.settings.language);
            i18n::set_language(&self.language);
        }

        let open = self.chain.iter().map(|c| c.open).sum();
        if open < self.editors || self.save_later {
            self.save(); // plugin settings may have changed in its window
        }
        self.editors = open;
        self.finish_job();
        if self.toast.as_ref().is_some_and(|t| Instant::now() > t.until) {
            self.toast = None;
        }

        self.updates.poll(self.settings.check_updates && !self.demo);
        if matches!(self.updates.install, Install::Ready) && !self.quitting {
            update::restart_at_the_end(Vec::new());
            self.quitting = true;
        }
        if seen && !self.announced {
            self.announce();
        }
        Duration::from_millis(match () {
            _ if seen => 16,
            _ if self.editors > 0 => 25,
            _ if self.chain.iter().any(|c| c.active) => 100,
            _ => 250,
        })
    }

    /// Takes the plugins out, so that they can work while the window is free. Bring them back with
    /// `plugins_back` right after `PluginWork::run`.
    pub fn plugins_out(&mut self) -> PluginWork {
        let rate = |kind| {
            let slot = self.audio.bus().zip(self.audio.slot(kind));
            slot.map(|(b, i)| b.slots[i].sample_rate.load(Relaxed)).filter(|r| *r >= 8_000).unwrap_or(48_000)
        };
        let work = PluginWork {
            wanted: Kind::ALL.map(|k| self.settings[k].profile().plugins.clone()),
            rates: Kind::ALL.map(rate),
            racks: std::mem::replace(&mut self.racks, Kind::ALL.map(|k| Rack::new(k, None))),
            jobs: std::mem::take(&mut self.jobs),
            audio: self.audio.clone(),
            failed: None,
        };
        self.racks_away = true;
        work
    }

    pub fn plugins_back(&mut self, mut work: PluginWork) {
        for kind in Kind::ALL {
            let (rack, chain) = (&mut work.racks[kind.i()], &mut self.chain[kind.i()]);
            chain.errors.clone_from(&rack.errors);
            chain.open = rack.open_editors();
            chain.active = rack.any_active();
            chain.latency = rack.latency_frames();
            chain.with_editor.clear();
            for e in &work.wanted[kind.i()] {
                if rack.get(e.id).is_some_and(|p| p.has_editor()) {
                    chain.with_editor.insert(e.id);
                }
            }
        }
        self.racks = work.racks;
        self.racks_away = false;
        if let Some(e) = work.failed {
            self.say(e, true);
        }
    }

    fn announce(&mut self) {
        let Some(r) = self.updates.newer().first() else { return };
        let more =
            t("Що нового, дивись у налаштуваннях", "See Settings for what is new", "Что нового, смотри в настройках");
        let text = format!("{}. {more}", is_out(r));
        self.announced = true;
        if !self.settings_open {
            self.say(text, false);
        }
    }

    fn finish_job(&mut self) {
        let Some(done) = self.job.as_ref().and_then(|j| j.try_recv().ok()) else { return };
        self.job = None;
        self.refresh_devices();
        match done {
            Ok(()) => {
                self.side = Side::Main;
                let text = if self.installed().is_empty() {
                    t(
                        "SimpleEQ відключено, звук як раніше",
                        "SimpleEQ is off, your sound is as before",
                        "SimpleEQ отключён, звук как раньше",
                    )
                } else {
                    t(
                        "Готово, Windows пропускає звук через SimpleEQ",
                        "Done, Windows runs your sound through SimpleEQ",
                        "Готово, Windows пропускает звук через SimpleEQ",
                    )
                };
                self.say(text, false);
            }
            Err(e) => self.say(e, true),
        }
    }

    /// The last thing before the program ends.
    pub fn shut_down(&mut self) {
        self.quitting = true;
        self.commit();
        self.save();
        self.send(); // tells the module not to wait for plugins any more
        self.racks.iter_mut().for_each(|r| r.shut_down(&self.audio));
    }

    // ---------------------------------------------------------------- pages

    pub fn show_kind(&mut self, kind: Kind) {
        self.settings_open = false;
        if self.kind == kind {
            return;
        }
        self.kind = kind;
        self.graph.selected = None;
        if self.side == Side::Devices {
            self.refresh_devices(); // a choice that was not applied on the other tab is dropped
        } else {
            self.side = Side::Main;
        }
    }

    /// Name of the page that is shown, for a program that takes over from this one.
    pub fn page(&self) -> &'static str {
        match (self.settings_open, self.kind) {
            (true, _) => "settings",
            (_, Kind::Input) => "input",
            (_, Kind::Output) => "output",
        }
    }

    pub fn show_page(&mut self, page: &str) {
        match page {
            "settings" => self.open_settings(),
            "output" => self.show_kind(Kind::Output),
            _ => self.show_kind(Kind::Input),
        }
    }

    pub fn open_settings(&mut self) {
        self.settings_open = true;
        if !self.updates.newer().is_empty() && !std::mem::replace(&mut self.news_seen, true) {
            self.news_open = true;
            self.toast = None; // it says the same
        }
        self.refresh_devices();
    }

    pub fn open_devices(&mut self, kind: Kind) {
        self.show_kind(kind);
        self.side = Side::Devices;
        self.refresh_devices();
    }

    pub fn open_picker(&mut self) {
        self.side = Side::Picker;
        self.search.clear();
    }

    /// Looks for a correction for the headphones, starting with what Windows calls them.
    pub fn open_headphones(&mut self) {
        let device = self.followed(Kind::Output).filter(|_| !self.demo);
        let names = device.map(|d| [d.adapter.clone(), d.name.clone()]).unwrap_or_default();
        self.search = names.into_iter().find(|n| !headphones::search(n, 1).is_empty()).unwrap_or_default();
        self.side = Side::Headphones;
    }

    pub fn banner(&self) -> Option<Banner> {
        if self.side != Side::Devices {
            if self.outdated {
                return Some(Banner::Outdated);
            }
            if !self.connected(self.kind) {
                return Some(Banner::NotConnected);
            }
        }
        (!self.settings[self.kind].enabled).then_some(Banner::Off)
    }

    // -------------------------------------------------------------- history

    pub fn save(&mut self) {
        self.save_later = self.racks_away;
        let Some(file) = self.file.clone().filter(|_| !self.racks_away) else { return };
        let mut copy = self.settings.clone();
        self.racks.iter_mut().for_each(|r| r.store_states(&mut copy));
        // Write aside first, so a crash cannot leave half a file.
        let temp = file.with_extension("tmp");
        let done = std::fs::write(&temp, copy.to_json()).and_then(|()| std::fs::rename(&temp, &file));
        if let Err(e) = done {
            let what = t(
                "Не вдалося зберегти налаштування:",
                "Could not save the settings:",
                "Не удалось сохранить настройки:",
            );
            self.say(format!("{what} {e}"), true);
        }
    }

    /// Groups quick edits into one undo step and saves them.
    fn track_changes(&mut self, busy: bool) {
        if self.settings == self.committed {
            self.changed_at = None;
            return;
        }
        let since = *self.changed_at.get_or_insert_with(Instant::now);
        if !busy && since.elapsed() >= Duration::from_millis(300) {
            self.commit();
        }
    }

    pub fn commit(&mut self) {
        if self.settings == self.committed {
            return;
        }
        self.undo.push(std::mem::replace(&mut self.committed, self.settings.clone()));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.changed_at = None;
        self.save();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.settings != self.committed
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn step_history(&mut self, back: bool) {
        self.commit();
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(s) = from.pop() {
            to.push(std::mem::replace(&mut self.settings, s));
            self.committed = self.settings.clone();
            self.save();
        }
    }

    // ------------------------------------------------------------- profiles

    pub fn select_profile(&mut self, i: usize) {
        self.settings[self.kind].active = i.min(self.settings[self.kind].profiles.len() - 1);
        self.graph.selected = None;
    }

    fn add_profile(&mut self, p: Profile) {
        self.settings[self.kind].profiles.push(p);
        self.select_profile(usize::MAX);
    }

    pub fn new_profile(&mut self) {
        let name = presets::numbered(self.settings[self.kind].profiles.len() + 1);
        self.add_profile(Profile { name, auto_preamp: self.kind == Kind::Output, ..Default::default() });
    }

    pub fn duplicate_profile(&mut self) {
        let mut p = self.profile().clone();
        p.name = presets::copy_of(&presets::shown(&p.name));
        p.plugins.iter_mut().for_each(|e| self.racks[self.kind.i()].fork_entry(e));
        self.add_profile(p);
    }

    pub fn rename_profile(&mut self, name: &str) {
        let name = name.trim();
        // The name in the field is the translated one; leaving it alone must not fix the language.
        if name.is_empty() || name == presets::shown(&self.profile().name) {
            return;
        }
        let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
        let old = std::mem::replace(&mut self.profile_mut().name, name.clone());
        // Speakers and microphones may both have a profile of this name; only one of them is renamed.
        let others: Vec<String> =
            (self.devices.iter().flatten().flatten()).filter(|d| d.kind != self.kind).map(|d| d.id.clone()).collect();
        for entry in &mut self.settings.device_profiles {
            if let Some((id, _)) = entry.split_once('\t').filter(|e| e.1 == old && !others.iter().any(|o| o == e.0)) {
                *entry = format!("{id}\t{name}");
            }
        }
    }

    pub fn delete_profile(&mut self) {
        let target = &mut self.settings[self.kind];
        if target.profiles.len() < 2 {
            return;
        }
        let i = target.active;
        target.profiles.remove(i);
        self.select_profile(i);
        self.say(
            t(
                "Профіль видалено. Ctrl+Z поверне його",
                "Profile deleted. Ctrl+Z brings it back",
                "Профиль удалён. Ctrl+Z вернёт его",
            ),
            false,
        );
    }

    /// Name of the headphones whose correction is in use.
    pub fn headphone(&self) -> Option<&'static str> {
        let name = &self.profile().name;
        headphones::search(name, 8)
            .into_iter()
            .map(|h| h.name)
            .find(|n| n == name)
            .filter(|_| self.kind == Kind::Output)
    }

    /// Takes the correction for these headphones. The page stays open, so that one can try several
    /// models; the one tried before makes room, unless it was changed or belongs to another device.
    /// Choosing a model that is in the list already brings the correction back as it was measured.
    pub fn add_headphone(&mut self, h: &Headphone) {
        let mut new = h.profile();
        if let Some(i) = self.settings.output.profiles.iter().position(|p| p.name == new.name) {
            let there = &mut self.settings.output.profiles[i];
            // Plugins are not part of the correction.
            new.plugins.clone_from(&there.plugins);
            let changed = std::mem::replace(there, new.clone()) != new;
            self.select_profile(i);
            if changed {
                self.say(
                    t(
                        "Повернуто чисту корекцію з AutoEq. Ctrl+Z поверне твої зміни",
                        "The correction from AutoEq is back. Ctrl+Z brings your changes back",
                        "Возвращена чистая коррекция из AutoEq. Ctrl+Z вернёт твои изменения",
                    ),
                    false,
                );
            }
            return;
        }
        let old = self.profile().clone();
        let untouched = headphones::search(&old.name, 8).iter().any(|h| h.name == old.name && h.profile() == old);
        let here = self.followed(Kind::Output).map(|d| d.id.clone()).unwrap_or_default();
        let elsewhere = (self.settings.device_profiles.iter().filter_map(|e| e.split_once('\t')))
            .any(|(id, name)| name == old.name && id != here);
        if untouched && !elsewhere {
            let i = self.settings.output.active;
            self.settings.output.profiles[i] = new;
            self.select_profile(i);
        } else {
            self.add_profile(new);
        }
    }

    pub fn import(&mut self, path: &Path) {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => return self.say(e.to_string(), true),
        };
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let got = apo_text::import(&name, &text);
        let own = text.lines().find_map(|l| l.trim().strip_prefix(OWN_LINE));
        let own = own.and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok());
        let mut profile = Profile { limiter: true, ..got.profile };
        let mut left_out = 0;
        if let Some(own) = &own {
            // The filter lines say what the gain comes to, this is how it was set.
            let gain = own["preamp_db"].as_f64().filter(|v| v.is_finite()).map(|v| v as f32);
            profile.preamp_db = gain.unwrap_or(profile.preamp_db).clamp(-GAIN_RANGE_DB, GAIN_RANGE_DB);
            profile.auto_preamp = own["auto_preamp"].as_bool().unwrap_or(false) && self.kind == Kind::Output;
            let all: Vec<PluginEntry> = serde_json::from_value(own["plugins"].clone()).unwrap_or_default();
            let count = all.len();
            // A file from somebody else must not make SimpleEQ load a program from just anywhere.
            profile.plugins = all.into_iter().filter(|e| self.in_plugin_folders(&e.path)).take(64).collect();
            profile.plugins.iter_mut().for_each(|e| e.id = plugins::new_id());
            left_out = count - profile.plugins.len();
        }
        let n = profile.bands.len();
        if n == 0 && own.is_none() {
            let text =
                t("У файлі немає жодного фільтра", "The file has no filters in it", "В файле нет ни одного фильтра");
            return self.say(text, true);
        }
        self.add_profile(profile);
        let mut text = match own {
            Some(_) => t("Профіль імпортовано", "Profile imported", "Профиль импортирован").to_owned(),
            None => format!("{} {n}", t("Додано точок:", "Points added:", "Добавлено точек:")),
        };
        if left_out > 0 {
            let why = t(
                "Плагінів пропущено, бо їх немає у твоїх папках із плагінами:",
                "Plugins left out, because they are not in your plugin folders:",
                "Плагинов пропущено, потому что их нет в твоих папках с плагинами:",
            );
            text += &format!(". {why} {left_out}");
        }
        if !got.skipped.is_empty() {
            let skipped = t("Рядків пропущено:", "Lines skipped:", "Пропущено строк:");
            text += &format!(". {skipped} {}", got.skipped.len());
        }
        self.say(text, left_out > 0);
    }

    /// Whether a plugin file lies in one of the folders the user chose for plugins.
    fn in_plugin_folders(&self, file: &str) -> bool {
        let plain = |p: &str| p.replace('/', "\\").to_lowercase();
        let file = plain(file);
        let inside = |folder: &String| {
            let folder = plain(folder);
            let folder = folder.trim_end_matches('\\');
            !folder.is_empty() && file.strip_prefix(folder).is_some_and(|rest| rest.starts_with('\\'))
        };
        !file.split('\\').any(|part| part == "..") && self.settings.plugin_folders.iter().any(inside)
    }

    /// Name for the exported file, without what Windows does not allow in one.
    pub fn export_name(&self) -> String {
        let name = presets::shown(&self.profile().name);
        let safe: String = name.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
        format!("{safe}.txt")
    }

    pub fn export(&mut self, path: &Path) {
        let mut p = self.profile().clone();
        // With the settings the plugins have at this moment.
        p.plugins.iter_mut().for_each(|e| self.racks[self.kind.i()].fork_entry(e));
        let own = serde_json::json!({ "preamp_db": p.preamp_db, "auto_preamp": p.auto_preamp, "plugins": p.plugins });
        match std::fs::write(path, format!("{}{OWN_LINE}{own}\n", apo_text::export(&p))) {
            Ok(()) => self.say(t("Збережено", "Saved", "Сохранено"), false),
            Err(e) => self.say(e.to_string(), true),
        }
    }

    // --------------------------------------------------------------- points

    /// Puts a new point where there is most room, so that it never hides behind another one.
    pub fn add_point(&mut self) {
        let mut all: Vec<f32> = self.profile().bands.iter().map(|b| b.freq.clamp(graph::LO, graph::HI)).collect();
        all.extend([graph::LO, graph::HI]);
        all.sort_by(f32::total_cmp);
        let gap = all.windows(2).max_by(|a, b| (a[1] / a[0]).total_cmp(&(b[1] / b[0])));
        let freq = match gap {
            Some(g) if all.len() > 2 => (g[0] * g[1]).sqrt().round(),
            _ => 1_000.0,
        };
        self.graph.selected = self.profile_mut().add_band(FilterKind::Peak, freq, 0.0, 1.0).or(self.graph.selected);
    }

    pub fn add_ten_points(&mut self) {
        ten_bands(self.profile_mut());
    }

    pub fn remove_point(&mut self) {
        let kind = self.kind;
        self.graph.remove_selected(self.settings[kind].profile_mut());
    }

    // -------------------------------------------------------------- devices

    pub fn refresh_devices(&mut self) {
        let list = simpleeq_setup::devices();
        if let Ok(l) = &list {
            self.picked = l.iter().filter(|d| d.installed).map(|d| d.id.clone()).collect();
        }
        self.devices = Some(list);
        self.outdated = !self.demo
            && !self.installed().is_empty()
            && setup::module().is_ok_and(|m| !simpleeq_setup::module_matches(&m));
    }

    fn installed(&self) -> Vec<&Device> {
        let all = self.devices.iter().flatten().flatten();
        all.filter(|d| d.installed).collect()
    }

    fn connected(&self, kind: Kind) -> bool {
        self.demo || self.installed().iter().any(|d| d.kind == kind)
    }

    /// The device the graph and the plugins work on: the one the user chose, or else the one
    /// Windows uses by default. Never a third one because of where sound happens to be.
    fn followed(&self, kind: Kind) -> Option<&Device> {
        let all: Vec<&Device> = self.installed().into_iter().filter(|d| d.kind == kind && d.active).collect();
        let id = &self.settings.follow[kind.i()];
        all.iter().find(|d| d.id == *id).or_else(|| all.iter().find(|d| d.is_default)).or(all.first()).copied()
    }

    /// Every device brings its own profile along.
    /// What is changed while a device is used is remembered for it.
    fn follow_devices(&mut self) {
        for kind in Kind::ALL {
            let k = kind.i();
            let Some((id, name)) = self.followed(kind).map(|d| (d.id.clone(), d.name_for_people())) else { continue };
            // None of this is a step to undo: nobody has pressed anything.
            let saved = self.settings == self.committed;
            let active = self.settings[kind].profile().name.clone();
            if self.at_device[k].as_ref() == Some(&id) {
                remember(&mut self.settings.device_profiles, &id, &active);
            } else {
                let first = self.at_device[k].replace(id.clone()).is_none();
                let own = remembered(&self.settings.device_profiles, &id).filter(|o| *o != active);
                if let Some(i) = own.and_then(|o| self.settings[kind].profiles.iter().position(|p| p.name == o)) {
                    self.settings[kind].active = i;
                    if self.kind == kind {
                        self.graph.selected = None;
                    }
                    if !first {
                        self.say(format!("{name}: {}", presets::shown(&self.settings[kind].profile().name)), false);
                    }
                }
            }
            if saved && self.settings != self.committed {
                self.committed = self.settings.clone();
                self.save();
            }
        }
    }

    /// What the button at the top right says. True when it is about a device that plays.
    pub fn device_status(&self) -> (String, Tone) {
        let khz = t("кГц", "kHz", "кГц");
        if self.demo {
            // Pictures for the documentation name a device instead.
            return match std::env::var("SIMPLEEQ_DEMO_DEVICE") {
                Ok(name) => (format!("{name} · 48 {khz}"), Tone::Normal),
                Err(_) => {
                    (t("Демо: звук вигаданий", "Demo: made-up sound", "Демо: звук выдуманный").into(), Tone::Warn)
                }
            };
        }
        let playing = self.with_slot(|s| {
            let rate = s.sample_rate.load(Relaxed) as f32 / 1000.0;
            format!("{} · {} {khz}", s.name(), num(rate, (rate.fract() > 0.0) as usize))
        });
        if let Some(text) = playing {
            return (text, Tone::Normal);
        }
        let (text, tone) = if self.listener.as_ref().is_some_and(|l| matches!(l.1.state(), State::Failed(_))) {
            let text = t(
                "Windows не дає доступу до мікрофона",
                "Windows blocks the microphone",
                "Windows не даёт доступа к микрофону",
            );
            (text, Tone::Warn)
        } else if self.connected(self.kind) {
            (t("Підключено, звуку немає", "Connected, no sound", "Подключено, звука нет"), Tone::Quiet)
        } else {
            (t("Не підключено", "Not connected", "Не подключено"), Tone::Warn)
        };
        (text.into(), tone)
    }

    /// Which device to work on, each with the profile that belongs to it. Empty when none is connected.
    pub fn device_choices(&self) -> Vec<DeviceChoice> {
        let devices: Vec<&Device> =
            self.installed().into_iter().filter(|d| d.kind == self.kind && d.active && !self.demo).collect();
        let Some(first) = devices.first() else { return Vec::new() };
        let chosen = devices.iter().any(|d| d.id == self.settings.follow[self.kind.i()]);
        let now = self.followed(self.kind).map(|d| d.id.clone()).unwrap_or_default();
        let mut rows = Vec::new();
        if devices.len() > 1 {
            rows.push(DeviceChoice {
                id: String::new(),
                name: t("За замовчуванням у Windows", "Windows default", "По умолчанию в Windows").into(),
                below: devices.iter().find(|d| d.is_default).unwrap_or(first).name_for_people(),
                on: !chosen,
            });
        }
        for d in &devices {
            let own = remembered(&self.settings.device_profiles, &d.id).filter(|_| d.id != now);
            rows.push(DeviceChoice {
                id: d.id.clone(),
                name: d.name_for_people(),
                below: presets::shown(own.unwrap_or(&self.profile().name)),
                on: d.id == now && (chosen || devices.len() == 1),
            });
        }
        rows
    }

    pub fn choose_device(&mut self, id: &str) {
        self.settings.follow[self.kind.i()] = id.into();
    }

    /// Lines of the page where devices are switched on and off.
    pub fn device_rows(&self) -> Result<Vec<DeviceRow>, String> {
        let list = match &self.devices {
            Some(Ok(l)) => l,
            Some(Err(e)) => return Err(e.clone()),
            None => return Ok(Vec::new()),
        };
        let now = self.with_slot(Slot::name).unwrap_or_default();
        let shown = list.iter().filter(|d| d.kind == self.kind && (d.active || d.installed));
        let row = |d: &Device| {
            let on = self.picked.contains(&d.id);
            let (below, tone) = if d.installed && simpleeq_setup::same_device(&d.full_name(), &now) {
                (format!("{} · {}", d.adapter, t("зараз працює", "in use now", "сейчас работает")), Tone::Good)
            } else {
                match &d.other_effect {
                    Some(e) if e == simpleeq_setup::OTHER_EQUALIZER => {
                        let text = if on {
                            t(
                                "Замінить інший еквалайзер",
                                "Will replace another equalizer",
                                "Заменит другой эквалайзер",
                            )
                        } else {
                            t(
                                "Тут працює інший еквалайзер",
                                "Another equalizer works here",
                                "Здесь работает другой эквалайзер",
                            )
                        };
                        (text.into(), Tone::Warn)
                    }
                    Some(e) => (format!("{} · {e}", d.adapter), Tone::Warn),
                    None if d.is_default => {
                        (format!("{} · {}", d.adapter, t("основний", "default", "основное")), Tone::Quiet)
                    }
                    None => (d.adapter.clone(), Tone::Quiet),
                }
            };
            DeviceRow { id: d.id.clone(), name: d.name.clone(), below, tone, on }
        };
        Ok(shown.map(row).collect())
    }

    /// Moves the switch of a device. Nothing happens in Windows until `apply_devices`.
    pub fn pick_device(&mut self, id: &str, on: bool) {
        if self.job.is_none() {
            if on {
                self.picked.insert(id.into())
            } else {
                self.picked.remove(id)
            };
        }
    }

    fn change(&self) -> Change {
        let list = self.devices.iter().flatten().flatten().cloned().collect::<Vec<_>>();
        change(&list, &self.picked, self.kind)
    }

    pub fn devices_changed(&self) -> bool {
        let c = self.change();
        !(c.add.is_empty() && c.drop.is_empty())
    }

    /// Something is being changed in Windows right now.
    pub fn working(&self) -> bool {
        self.job.is_some()
    }

    pub fn apply_devices(&mut self) {
        if self.demo || self.working() || !self.devices_changed() {
            return;
        }
        let Change { add, drop, last } = self.change();
        self.save(); // the module reads this file when it starts
        self.job = Some(setup::apply(add, drop, last));
    }

    /// Replaces the part inside Windows by the one of this version.
    pub fn update_module(&mut self) {
        if self.demo || self.working() {
            return;
        }
        self.save();
        let ids = self.installed().iter().map(|d| d.id.clone()).collect();
        self.job = Some(setup::apply(ids, Vec::new(), false));
    }

    pub fn can_leave_windows(&self) -> bool {
        !self.installed().is_empty() && !self.working() && !self.demo
    }

    pub fn leave_windows(&mut self) {
        if self.can_leave_windows() {
            self.set_autostart(false);
            self.job = Some(setup::apply(Vec::new(), Vec::new(), true));
        }
    }

    pub fn autostart(&self) -> bool {
        self.autostart
    }

    pub fn set_autostart(&mut self, on: bool) {
        if cfg!(test) || self.demo {
            return;
        }
        match setup::set_autostart(on) {
            Ok(()) => self.autostart = on,
            Err(e) => self.say(e, true),
        }
    }

    // ---------------------------------------------------------------- sound

    /// Reads the live channel of the page that is shown, if sound runs through it.
    fn with_slot<R>(&self, read: impl FnOnce(&Slot) -> R) -> Option<R> {
        self.with_slot_of(self.kind, read)
    }

    fn with_slot_of<R>(&self, kind: Kind, read: impl FnOnce(&Slot) -> R) -> Option<R> {
        let bus = self.audio.bus()?;
        let slot = &bus.slots[self.audio.slot(kind)?];
        slot.is_live(now_ms()).then(|| read(slot))
    }

    /// The lines of the live sound in the graph. `dt` is the time since the last call in seconds.
    pub fn sound(&mut self, v: &crate::graph::View, dt: f32) -> crate::graph::Sound {
        let bus = self.audio.bus();
        let slot = bus.as_ref().zip(self.audio.slot(self.kind)).map(|(b, i)| &b.slots[i]);
        self.graph.sound(v, slot, dt)
    }

    /// Whether the graph and the meters have to be drawn again now. Without sound they stand still,
    /// and drawing them sixty times a second all the same took a tenth of a processor core.
    pub fn wants_frame(&mut self) -> bool {
        let (before, after) = self.with_slot(Slot::peaks).unwrap_or_default();
        let peak = before.into_iter().chain(after).filter(|v| v.is_finite()).fold(0.0, f32::max);
        // A bar of a meter is visible from -48 dB on.
        let bars = self.meters.iter().flatten().any(|m| *m > -48.0);
        self.pace.draws(self.graph.is_still() && !bars, peak, Instant::now())
    }

    /// Lets the level meters rise at once and fall slowly.
    pub fn move_meters(&mut self, dt: f32) {
        let peaks = self.with_slot(Slot::peaks).unwrap_or_default();
        for (shown, now) in self.meters.iter_mut().zip([peaks.0, peaks.1]) {
            for (s, n) in shown.iter_mut().zip(now) {
                let n = if n.is_finite() { gain_to_db(n) } else { -90.0 };
                *s = n.max(*s - 32.0 * dt.min(0.1)).clamp(-90.0, 24.0);
            }
        }
    }

    /// Working out the headroom takes thousands of steps, so only after a change.
    fn rt(&mut self, kind: Kind) -> RtParams {
        let target = &self.settings[kind];
        match &self.ready[kind.i()] {
            Some((made_from, rt)) if made_from == target => *rt,
            _ => {
                let rt = target.to_rt();
                self.ready[kind.i()] = Some((target.clone(), rt));
                rt
            }
        }
    }

    /// Sends settings to the audio module whenever they or the connection change.
    fn send(&mut self) {
        let Some(bus) = self.audio.bus() else { return };
        let same_bus = self.sent_to.as_ref().is_some_and(|b| Arc::ptr_eq(b, &bus));
        for kind in Kind::ALL {
            let mut rt = self.rt(kind);
            let target = &self.settings[kind];
            rt.enabled &= !self.quitting as u32;
            rt.buffered = self.settings.plugin_buffer as u32;
            let busy = self.chain[kind.i()].active;
            rt.plugins = (target.enabled && !self.quitting && busy) as u32;
            if kind == Kind::Output && self.hearing {
                // The user wants to hear what the microphone sounds like, not their headphones' profile.
                (rt.enabled, rt.plugins) = (0, 0);
            }
            if !same_bus || self.sent[kind.i()] != Some(rt) {
                bus.write_params(kind, &rt);
                self.sent[kind.i()] = Some(rt);
            }
        }
        self.sent_to = Some(bus);
    }

    /// Windows runs effects on a microphone only while somebody records.
    fn listen(&mut self, looking: bool) {
        let want = looking && !self.demo && self.job.is_none();
        let mic = self.followed(Kind::Input).filter(|_| want).map(|d| d.id.clone());
        if self.listener.as_ref().map(|l| &l.0) != mic.as_ref() {
            self.listener = mic.map(|id| (id.clone(), Listener::new(&id, Kind::Input)));
        }
    }

    pub fn hearing(&self) -> bool {
        self.hearing
    }

    pub fn hears_after(&self) -> bool {
        self.hear_after.load(Relaxed)
    }

    pub fn hear_what(&mut self, after: bool) {
        self.hear_after.store(after, Relaxed);
    }

    /// How much louder or quieter than the microphone the user hears it, in dB.
    pub fn hear_db(&self) -> f32 {
        listening(&self.settings.effects)
    }

    pub fn set_hear_db(&mut self, db: f32) {
        set_listening(&mut self.settings.effects, db);
    }

    /// Starts or stops playing the microphone to the user.
    pub fn toggle_hearing(&mut self) {
        self.hearing = !self.hearing && self.kind == Kind::Input;
        // Without processing there would be no difference to hear.
        if self.hearing && !std::mem::replace(&mut self.settings.input.enabled, true) {
            self.say(t("Обробку входу ввімкнено", "Input processing is on", "Обработка входа включена"), false);
        }
    }

    /// Plays the microphone to the user, only while they look at it.
    fn hear(&mut self, looking: bool) {
        self.hearing &= looking && self.kind == Kind::Input;
        if !self.hearing || self.demo || cfg!(test) {
            self.player = None;
            return;
        }
        let db = self.hear_db();
        let volume = if db <= HEAR_DB.0 { 0.0 } else { 10f32.powf(db / 20.0) };
        self.hear_volume.store(volume.to_bits(), Relaxed);
        const RATE: u32 = 48_000;
        if self.player.is_none() {
            let mut ear = self.audio.ear(Kind::Input, self.hear_after.clone(), self.hear_volume.clone(), RATE);
            self.player = Some((Player::start(RATE, move |out| ear.fill(out)), Instant::now()));
        }
        if self.player.as_ref().is_some_and(|(p, since)| p.failed() && since.elapsed() > Duration::from_secs(2)) {
            self.hearing = false;
            let text = t(
                "Не вдалося відтворити звук у навушниках",
                "The sound could not be played in your headphones",
                "Не удалось воспроизвести звук в наушниках",
            );
            self.say(text, true);
        }
    }

    /// What SimpleEQ costs: delay and load, and whether it is too slow.
    pub fn cost(&self) -> Option<(String, bool)> {
        let k = self.kind.i();
        self.with_slot(|s| {
            let rate = s.sample_rate.load(Relaxed).max(8_000) as f32;
            let frames = s.latency.load(Relaxed) as usize + self.chain[k].latency;
            let busy = self.chain[k].active;
            let load = (s.cost() + if busy { self.audio.load(self.kind) } else { 0.0 }) * 100.0;
            let text = format!(
                "{} {} {} · {} {}%",
                t("Затримка", "Delay", "Задержка"),
                num(frames as f32 * 1000.0 / rate, 0),
                t("мс", "ms", "мс"),
                t("обробка", "processing", "обработка"),
                num(load, 1),
            );
            (text, s.missed.load(Relaxed) > 20 && load > 35.0)
        })
    }

    // -------------------------------------------------------------- plugins

    pub fn add_folders(&mut self, folders: Vec<PathBuf>) {
        for dir in folders.iter().map(|d| d.display().to_string()) {
            if !self.settings.plugin_folders.contains(&dir) {
                self.settings.plugin_folders.push(dir);
            }
        }
        self.scan = None; // looked through again when the list is shown
    }

    pub fn remove_folder(&mut self, i: usize) {
        if i < self.settings.plugin_folders.len() {
            self.settings.plugin_folders.remove(i);
            self.scan = None;
        }
    }

    pub fn usual_folders(&mut self) -> Vec<PathBuf> {
        self.usual_folders.get_or_insert_with(simpleeq_host::default_folders).clone()
    }

    /// What is known about the plugins in the chosen folders. The first call starts the search.
    pub fn scan(&mut self) -> Option<Arc<ScanState>> {
        if self.settings.plugin_folders.is_empty() {
            return None;
        }
        let folders = &self.settings.plugin_folders;
        Some(self.scan.get_or_insert_with(|| plugins::scan(folders)).clone())
    }

    pub fn scan_again(&mut self) {
        self.scan = None;
        self.scan();
    }

    /// Plugins that match the text in the search field.
    pub fn found_plugins(&mut self) -> Vec<PluginInfo> {
        let needle = self.search.trim().to_lowercase();
        let Some(scan) = self.scan() else { return Vec::new() };
        let fits =
            |p: &&PluginInfo| p.name.to_lowercase().contains(&needle) || p.vendor.to_lowercase().contains(&needle);
        scan.found.lock().unwrap().iter().filter(fits).cloned().collect()
    }

    pub fn add_plugin(&mut self, p: &PluginInfo) {
        self.compare[self.kind.i()] = true; // people want to see at once what it does
        self.profile_mut().plugins.push(plugins::entry(p));
        self.side = Side::Main;
    }

    pub fn move_plugin(&mut self, from: usize, to: usize) {
        let list = &mut self.profile_mut().plugins;
        if from < list.len() && to < list.len() {
            let e = list.remove(from);
            list.insert(to, e);
        }
    }

    pub fn remove_plugin(&mut self, id: u64) {
        self.profile_mut().plugins.retain(|e| e.id != id);
    }

    pub fn plugin_error(&self, id: u64) -> Option<&String> {
        self.chain[self.kind.i()].errors.get(&id)
    }

    pub fn has_editor(&self, id: u64) -> bool {
        self.chain[self.kind.i()].with_editor.contains(&id)
    }

    /// Done with the next `PluginWork`.
    pub fn ask_plugin(&mut self, id: u64, job: Job) {
        if let (Job::Reset, Some(e)) = (job, self.profile_mut().plugins.iter_mut().find(|e| e.id == id)) {
            e.state.clear();
        }
        self.jobs.push((self.kind, id, job));
    }

    // -------------------------------------------------------------- updates

    /// The versions the popup is about: those that are out, or else this one.
    pub fn news(&self) -> (String, Vec<Release>) {
        let newer = self.updates.newer();
        match newer.first() {
            Some(r) => (is_out(r), newer.to_vec()),
            None => {
                let title = if self.updated {
                    t("Оновлено до SimpleEQ {}", "Updated to SimpleEQ {}", "Обновлено до SimpleEQ {}")
                } else {
                    t("Що нового в SimpleEQ {}", "What is new in SimpleEQ {}", "Что нового в SimpleEQ {}")
                };
                let own = update::own_news().into_iter().take(1).collect();
                (title.replace("{}", env!("CARGO_PKG_VERSION")), own)
            }
        }
    }

    pub fn open_news(&mut self) {
        (self.news_open, self.updated) = (true, false);
    }

    /// The first thing after an update: that it worked, what is new, and where the program is.
    pub fn welcome(&mut self) {
        self.open_settings();
        (self.news_open, self.updated) = (true, true);
    }

    /// Where the updated program is. People look for a new file, and there is none.
    pub fn place_after_update(&self) -> Option<String> {
        let exe = std::env::current_exe().ok().filter(|_| self.updated && self.updates.newer().is_empty())?;
        let text = t(
            "Нового файлу немає, оновився той самий:\n{}",
            "There is no new file, this one was updated:\n{}",
            "Нового файла нет, обновился тот же:\n{}",
        );
        Some(text.replace("{}", &exe.display().to_string()))
    }

    pub fn install_update(&mut self) {
        if !self.demo && !cfg!(test) {
            self.updates.install();
        }
    }
}

/// What has to happen so that SimpleEQ runs on the picked devices of one kind.
struct Change {
    add: Vec<String>,
    drop: Vec<String>,
    /// Nothing of either kind is left afterwards.
    last: bool,
}

fn change(list: &[Device], picked: &BTreeSet<String>, kind: Kind) -> Change {
    let ids = |keep: &dyn Fn(&Device) -> bool| -> Vec<String> {
        list.iter().filter(|d| keep(d)).map(|d| d.id.clone()).collect()
    };
    let wanted = |d: &Device| if d.kind == kind { picked.contains(&d.id) } else { d.installed };
    Change {
        add: ids(&|d| wanted(d) && !d.installed),
        drop: ids(&|d| !wanted(d) && d.installed),
        last: !list.iter().any(wanted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, kind: Kind, is_default: bool, installed: bool) -> Device {
        Device {
            id: id.into(),
            kind,
            name: id.into(),
            adapter: String::new(),
            is_default,
            active: true,
            installed,
            other_effect: None,
        }
    }

    fn step(m: &mut SimpleEq) {
        let mut work = m.plugins_out();
        work.run();
        m.plugins_back(work);
        m.tick(true, true, false);
    }

    #[test]
    fn unreadable_settings_are_never_written_over() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("simpleeq-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, aside) = (dir.join("settings.json"), dir.join("settings.broken.json"));
        assert!(load(&file).unwrap() == starter(), "no file: somebody new");

        let mut mine = starter();
        mine.output.profiles[0].name = "Mine".into();
        std::fs::write(&file, mine.to_json()).unwrap();
        assert!(load(&file).unwrap() == mine);

        // Another program holds the file.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        assert_eq!(load(&file).err(), Some(Unreadable::StillThere));
        drop(held);
        assert!(load(&file).unwrap() == mine, "still there afterwards");

        for damaged in [&b"{ half"[..], &[0xff, 0xfe, 0x00]] {
            std::fs::write(&file, damaged).unwrap();
            assert_eq!(load(&file).err(), Some(Unreadable::SetAside));
            assert_eq!(std::fs::read(&aside).unwrap(), damaged);
            assert!(!file.exists());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tab_changes_only_its_own_devices() {
        let list = [
            device("speakers", Kind::Output, false, true),
            device("headphones", Kind::Output, false, false),
            device("microphone", Kind::Input, false, true),
        ];
        let pick = |ids: &[&str]| ids.iter().map(|i| i.to_string()).collect::<BTreeSet<_>>();

        let c = change(&list, &pick(&["headphones"]), Kind::Output);
        assert_eq!((c.add, c.drop, c.last), (vec!["headphones".into()], vec!["speakers".into()], false));
        let c = change(&list, &pick(&[]), Kind::Output);
        assert_eq!((c.add.len(), c.drop.len(), c.last), (0, 1, false), "the microphone stays connected");
        let c = change(&list[1..], &pick(&[]), Kind::Input);
        assert!(c.last, "nothing is left, so SimpleEQ can leave Windows");
    }

    #[test]
    fn nothing_is_searched_until_a_folder_is_chosen() {
        let mut m = SimpleEq::new(true, "folder");
        assert!(starter().plugin_folders.is_empty());
        assert!(m.scan().is_none() && m.found_plugins().is_empty());
        m.add_folders(vec!["C:\\A".into(), "C:\\A".into()]);
        assert_eq!(m.settings.plugin_folders, ["C:\\A"]);
        assert!(m.scan().is_some());
    }

    #[test]
    fn switches_that_are_gone_leave_nothing_stuck() {
        let mut s = demo_settings("mic");
        for kind in Kind::ALL {
            for (i, p) in s[kind].profiles.iter_mut().enumerate() {
                (p.limiter, p.auto_preamp) = (false, i % 2 == 0);
            }
        }
        without_switches(&mut s);
        assert!(Kind::ALL.iter().all(|k| s[*k].profiles.iter().all(|p| p.limiter)));
        assert!(s.input.profiles.iter().all(|p| !p.auto_preamp));
        assert!(
            s.output.profiles[0].auto_preamp && !s.output.profiles[1].auto_preamp,
            "speakers stay as loud as they were"
        );
    }

    #[test]
    fn a_new_user_has_one_profile() {
        let m = SimpleEq::new(true, "empty");
        for kind in Kind::ALL {
            let names: Vec<_> = m.settings[kind].profiles.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, ["Default"]);
        }
    }

    #[test]
    fn trying_headphones_leaves_no_litter() {
        let mut m = SimpleEq::new(true, "empty");
        let models = headphones::search("sennheiser hd", 3);
        let names = |m: &SimpleEq| m.settings.output.profiles.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        for h in &models {
            m.add_headphone(h);
            assert_eq!((names(&m), m.headphone()), (vec!["Default".into(), h.name.to_owned()], Some(h.name)));
        }
        // Changed by hand, it stays.
        m.profile_mut().preamp_db = 2.0;
        m.add_headphone(&models[0]);
        assert_eq!(names(&m).len(), 3);
        // So does one that other headphones use.
        m.settings.device_profiles = vec![format!("other\t{}", models[0].name)];
        m.add_headphone(&models[1]);
        assert_eq!(names(&m).len(), 4);
        m.select_profile(0);
        assert_eq!(m.headphone(), None);
    }

    #[test]
    fn choosing_the_same_headphones_again_brings_the_correction_back() {
        let mut m = SimpleEq::new(true, "empty");
        let h = &headphones::search("Apple AirPods", 1)[0];
        m.add_headphone(h);
        let clean = m.profile().clone();
        let own = |m: &mut SimpleEq| {
            m.profile_mut().bands[0].gain_db += 6.0;
            m.profile_mut().preamp_db = -3.0;
            m.commit();
            m.profile().clone()
        };
        let changed = own(&mut m);
        assert_eq!(changed.name, clean.name, "a changed profile keeps its name");
        m.add_headphone(h);
        assert_eq!((m.profile(), m.settings.output.profiles.len()), (&clean, 2));
        m.commit();
        m.step_history(true);
        assert_eq!(m.profile(), &changed, "nothing is lost");
        // Also when another profile is in use at that moment.
        m.select_profile(0);
        m.add_headphone(h);
        assert_eq!((m.profile(), m.settings.output.active), (&clean, 1));
    }

    #[test]
    fn the_last_profile_cannot_be_deleted() {
        let mut m = SimpleEq::new(true, "main");
        for _ in 0..20 {
            m.delete_profile();
        }
        assert_eq!((m.settings.output.profiles.len(), m.settings.output.active), (1, 0));
    }

    #[test]
    fn the_graph_stays_on_the_chosen_device() {
        let mut m = SimpleEq::new(true, "mic");
        let mic = |id, is_default, installed| device(id, Kind::Input, is_default, installed);
        let followed = |m: &SimpleEq| m.followed(Kind::Input).map(|d| d.id.clone());
        m.devices = Some(Ok(vec![mic("a", false, true), mic("b", true, true), mic("c", false, false)]));
        assert_eq!(followed(&m).as_deref(), Some("b"), "the default of Windows");
        m.choose_device("a");
        assert_eq!(followed(&m).as_deref(), Some("a"));
        m.choose_device("c");
        assert_eq!(followed(&m).as_deref(), Some("b"), "SimpleEQ is not on that one");
        m.devices = Some(Ok(vec![mic("a", false, true), mic("c", true, false)]));
        assert_eq!(followed(&m).as_deref(), Some("a"), "the only one there is");
    }

    /// Plugs in microphones "a" and "b", one of them as the default of Windows.
    fn on(m: &mut SimpleEq, first: bool) -> usize {
        m.devices = Some(Ok(vec![device("a", Kind::Input, first, true), device("b", Kind::Input, !first, true)]));
        m.follow_devices();
        m.follow_devices();
        m.settings.input.active
    }

    #[test]
    fn every_device_brings_its_own_profile() {
        let mut m = SimpleEq::new(true, "mic");
        m.select_profile(1);
        assert_eq!(on(&mut m, true), 1);
        assert_eq!(on(&mut m, false), 1, "a new device starts with what is there");
        m.select_profile(4);
        assert_eq!(on(&mut m, false), 4);
        assert_eq!(on(&mut m, true), 1);
        assert_eq!(on(&mut m, false), 4);
        // Chosen by hand, by name after a deletion, and gone altogether.
        m.choose_device("a");
        assert_eq!(on(&mut m, false), 1);
        m.settings.input.profiles.remove(0);
        m.settings.input.active = 0;
        m.choose_device("");
        assert_eq!(on(&mut m, false), 3);
        m.settings.input.profiles.remove(0);
        m.settings.input.active = 2;
        assert_eq!(on(&mut m, true), 2, "its profile was deleted, so the present one stays");
        assert_eq!(m.settings.output.active, 0);
    }

    #[test]
    fn a_change_of_device_is_no_step_to_undo() {
        let mut m = SimpleEq::new(true, "mic");
        on(&mut m, true);
        on(&mut m, false);
        assert!(!m.can_undo());
    }

    #[test]
    fn a_renamed_profile_stays_with_its_device() {
        let mut m = SimpleEq::new(true, "mic");
        m.select_profile(1);
        on(&mut m, true);
        m.rename_profile("  Stream\t1 ");
        assert_eq!(m.profile().name, "Stream1");
        on(&mut m, true);
        on(&mut m, false);
        m.select_profile(0);
        on(&mut m, false);
        assert_eq!(on(&mut m, true), 1);
        m.rename_profile("   ");
        assert_eq!(m.profile().name, "Stream1");
    }

    #[test]
    fn renaming_leaves_the_other_tab_alone() {
        let mut m = SimpleEq::new(true, "empty");
        let (mic, speakers) = (device("a", Kind::Input, true, true), device("s", Kind::Output, true, true));
        m.devices = Some(Ok(vec![mic, speakers]));
        m.follow_devices();
        m.follow_devices();
        assert_eq!(m.settings.device_profiles, ["s\tDefault", "a\tDefault"]);
        m.show_kind(Kind::Output);
        m.rename_profile("Music");
        assert_eq!(m.settings.device_profiles, ["s\tMusic", "a\tDefault"]);
    }

    #[test]
    fn listening_ends_when_one_goes_elsewhere() {
        let mut m = SimpleEq::new(true, "hear");
        step(&mut m);
        let processed = |m: &SimpleEq| m.sent.map(|rt| rt.unwrap().enabled);
        assert!(m.hearing);
        assert_eq!(processed(&m), [0, 1], "the headphones play the microphone as it is");
        m.show_kind(Kind::Output);
        step(&mut m);
        assert_eq!(processed(&m), [1, 1]);
        m.show_kind(Kind::Input);
        step(&mut m);
        assert!(!m.hearing, "it must not start again by itself");
    }

    #[test]
    fn listening_switches_the_processing_on() {
        let mut m = SimpleEq::new(true, "off");
        step(&mut m);
        assert_eq!(m.sent[1].unwrap().enabled, 0);
        assert_eq!(m.banner(), Some(Banner::Off));
        m.toggle_hearing();
        step(&mut m);
        assert!(m.hearing && m.settings.input.enabled && m.banner().is_none());
        assert_eq!(m.sent.map(|rt| rt.unwrap().enabled), [0, 1]);
    }

    #[test]
    fn undo_brings_everything_back() {
        let mut m = SimpleEq::new(true, "main");
        let start = m.settings.clone();
        m.settings.theme = "day".into();
        m.commit();
        m.add_point();
        assert!(m.can_undo() && !m.can_redo());
        m.step_history(true);
        m.step_history(true);
        assert_eq!(m.settings, start);
        m.step_history(false);
        assert_eq!(m.settings.theme, "day");
        assert!(m.can_redo());
    }

    #[test]
    fn an_edit_is_one_step_however_long_it_takes() {
        let mut m = SimpleEq::new(true, "main");
        for i in 0..5 {
            m.profile_mut().preamp_db = i as f32;
            m.tick(true, true, true);
        }
        assert_eq!(m.undo.len(), 0, "the button is still down");
        std::thread::sleep(Duration::from_millis(320));
        step(&mut m);
        assert_eq!(m.undo.len(), 1);
    }

    #[test]
    fn an_exported_profile_comes_back_whole() {
        let dir = std::env::temp_dir().join(format!("simpleeq-io-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = SimpleEq::new(true, "main");
        m.settings.plugin_folders = vec!["C:\\Plugins\\".into()];
        let plugin = |path: &str, state: &[u8]| PluginEntry {
            id: plugins::new_id(),
            format: PluginFormat::Vst2,
            path: path.into(),
            class_id: String::new(),
            name: "One".into(),
            vendor: String::new(),
            enabled: false,
            state: state.to_vec(),
        };
        let mine = plugin("c:/plugins/Sub/one.dll", &[1, 2, 3]);
        let foreign =
            ["D:\\Elsewhere\\two.dll", "C:\\PluginsOther\\x.dll", "C:\\Plugins\\..\\x.dll", "\\\\pc\\share\\x.dll"];
        m.profile_mut().plugins = [mine.clone()].into_iter().chain(foreign.map(|f| plugin(f, &[]))).collect();
        (m.profile_mut().auto_preamp, m.profile_mut().preamp_db) = (true, -2.5);
        let (before, count) = (m.profile().clone(), m.settings.output.profiles.len());
        let file = dir.join("My sound.txt");
        m.export(&file);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("Filter 1: ON") && text.lines().filter(|l| l.starts_with(OWN_LINE)).count() == 1);

        m.import(&file);
        let back = m.profile().clone();
        assert_eq!(m.settings.output.profiles.len(), count + 1);
        assert_eq!((back.name.as_str(), back.preamp_db, back.auto_preamp), ("My sound", -2.5, true));
        assert_eq!(back.bands.len(), before.bands.len());
        for (a, b) in back.bands.iter().zip(&before.bands) {
            assert!((a.kind, a.enabled, a.channels) == (b.kind, b.enabled, b.channels));
            assert!(
                (a.freq - b.freq).abs() < 0.06 && (a.gain_db - b.gain_db).abs() < 0.006 && (a.q - b.q).abs() < 0.001
            );
        }
        // Only the plugin from a folder the user chose, with its settings and an identity of its own.
        assert_eq!(back.plugins.len(), 1);
        let p = &back.plugins[0];
        assert!(p.path == mine.path && p.state == [1, 2, 3] && !p.enabled && p.id != mine.id);
        assert!(m.toast.as_ref().is_some_and(|t| t.bad && t.text.contains('4')), "it says what was left out");

        // A microphone profile with plugins and no points at all.
        m.show_kind(Kind::Input);
        m.profile_mut().bands.clear();
        m.profile_mut().plugins = vec![mine.clone()];
        m.export(&file);
        m.import(&file);
        assert!(m.profile().bands.is_empty() && m.profile().plugins.len() == 1 && !m.profile().auto_preamp);
        assert!(m.toast.as_ref().is_some_and(|t| !t.bad));

        // A file from another program works as before, and one without filters adds nothing.
        std::fs::write(&file, "Preamp: -3 dB\nFilter 1: ON PK Fc 100 Hz Gain 2 dB Q 1\n").unwrap();
        m.import(&file);
        assert_eq!((m.profile().bands.len(), m.profile().preamp_db), (1, -3.0));
        let count = m.settings.input.profiles.len();
        for nothing in ["hello", "# SimpleEQ profile: not json"] {
            std::fs::write(&file, nothing).unwrap();
            m.import(&file);
            assert!(m.settings.input.profiles.len() == count && m.toast.as_ref().is_some_and(|t| t.bad), "{nothing}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_update_says_that_it_worked() {
        let mut m = SimpleEq::new(true, "main");
        assert!(m.place_after_update().is_none());
        m.welcome();
        assert!(m.settings_open && m.news_open && m.news().1.len() == 1);
        let title = m.news().0;
        assert!(title.contains(env!("CARGO_PKG_VERSION")) && m.place_after_update().unwrap().contains(".exe"));
        // Asked for later, it is only the news.
        m.news_open = false;
        m.open_news();
        assert!(m.news_open && m.news().0 != title && m.place_after_update().is_none());
    }

    #[test]
    fn news_open_by_themselves_once() {
        let mut m = SimpleEq::new(true, "main");
        m.updates.pretend(r#"[{"version":"99.1.0","uk":["а"],"en":["a"],"ru":["а"]}]"#);
        step(&mut m);
        assert!(m.toast.is_some());
        m.open_settings();
        assert!(m.settings_open && m.news_open && m.toast.is_none());
        assert_eq!(m.news().1.len(), 1);
        m.news_open = false;
        m.show_kind(Kind::Output);
        m.open_settings();
        assert!(!m.news_open, "it does not come back by itself");
    }

    #[test]
    fn plugins_change_places() {
        let mut m = SimpleEq::new(true, "empty");
        let info = |n: &str| PluginInfo {
            format: PluginFormat::Vst3,
            path: format!("C:\\{n}.vst3"),
            class_id: String::new(),
            name: n.into(),
            vendor: String::new(),
            is_instrument: false,
        };
        for n in ["a", "b", "c"] {
            m.add_plugin(&info(n));
        }
        let names = |m: &SimpleEq| m.profile().plugins.iter().map(|p| p.name.clone()).collect::<String>();
        m.move_plugin(2, 0);
        assert_eq!(names(&m), "cab");
        m.move_plugin(0, 7);
        assert_eq!(names(&m), "cab");
        let id = m.profile().plugins[1].id;
        m.remove_plugin(id);
        assert_eq!(names(&m), "cb");
    }

    #[test]
    fn a_missing_plugin_is_reported() {
        let mut m = SimpleEq::new(true, "empty");
        let gone = PluginInfo {
            format: PluginFormat::Vst2,
            path: "C:\\no\\such.dll".into(),
            class_id: String::new(),
            name: "gone".into(),
            vendor: String::new(),
            is_instrument: false,
        };
        m.add_plugin(&gone);
        let id = m.profile().plugins[0].id;
        step(&mut m);
        assert!(m.plugin_error(id).is_some() && !m.has_editor(id));
        for job in [Job::Editor, Job::Reset, Job::Retry] {
            m.ask_plugin(id, job);
            step(&mut m);
            assert!(m.plugin_error(id).is_some());
        }
        m.remove_plugin(id);
        step(&mut m);
        assert!(m.plugin_error(id).is_none());
    }

    /// Sound in real time through real plugins, first in peace, then on a busy computer, then while
    /// everything is changed without a pause. `SIMPLEEQ_STRESS` names the plugin files, with `;` between.
    #[test]
    #[ignore = "a stress run of half a minute, in release"]
    fn stress() {
        let files = std::env::var("SIMPLEEQ_STRESS").expect("SIMPLEEQ_STRESS=one.dll;two.vst3");
        let mut m = SimpleEq::new(true, "mic");
        let infos: Vec<PluginInfo> = (files.split(';').map(Path::new))
            .flat_map(|f| {
                let vst3 = f.extension().is_some_and(|e| e.eq_ignore_ascii_case("vst3"));
                simpleeq_host::probe(if vst3 { PluginFormat::Vst3 } else { PluginFormat::Vst2 }, f).unwrap()
            })
            .collect();
        infos.iter().for_each(|i| m.add_plugin(i));
        step(&mut m);
        std::thread::sleep(Duration::from_millis(500));
        let (mut n, spin) = (77u32, Arc::new(AtomicBool::new(false)));
        for (phase, seconds) in [("calm", 6), ("busy computer", 8), ("storm", 12), ("calm again", 4)] {
            spin.store(phase == "busy computer", Relaxed);
            for _ in 0..if phase == "busy computer" { 12 } else { 0 } {
                let spin = spin.clone();
                std::thread::spawn(move || while spin.load(Relaxed) {});
            }
            let bus = m.audio.bus().unwrap();
            let slot = m.audio.slot(Kind::Input).expect("sound");
            let (missed, pos) = (bus.slots[slot].missed.load(Relaxed), bus.slots[slot].scope_pos.load(Relaxed));
            let (start, mut slowest, mut loudest, mut turns) = (Instant::now(), Duration::ZERO, 0f32, 0);
            while start.elapsed() < Duration::from_secs(seconds) {
                let mut next = |limit: u32| {
                    n ^= n << 13;
                    n ^= n >> 17;
                    n ^= n << 5;
                    n % limit
                };
                if phase == "storm" {
                    let (what, a, b) = (next(12), next(16) as usize, next(16) as usize);
                    let count = m.profile().plugins.len();
                    match what {
                        0 if count < 12 => m.add_plugin(&infos[a % infos.len()]),
                        1 if count > 1 => m.remove_plugin(m.profile().plugins[a % count].id),
                        2 | 3 if count > 0 => m.move_plugin(a % count, b % count),
                        4 | 5 if count > 0 => m.profile_mut().plugins[a % count].enabled ^= true,
                        6 => m.select_profile(a),
                        7 => m.duplicate_profile(),
                        8 => m.delete_profile(),
                        9 => m.step_history(a < 11),
                        10 => m.add_point(),
                        _ => m.profile_mut().preamp_db = a as f32 * 4.0 - 30.0,
                    }
                    m.commit();
                }
                let began = Instant::now();
                step(&mut m);
                slowest = slowest.max(began.elapsed());
                let (_, out) = bus.slots[slot].peaks();
                assert!(out.iter().all(|v| v.is_finite() && *v <= 0.991), "{phase}: {out:?}");
                loudest = loudest.max(out[0].max(out[1]));
                turns += 1;
                std::thread::sleep(Duration::from_millis(8));
            }
            let blocks = (bus.slots[slot].scope_pos.load(Relaxed) - pos) / 480;
            println!(
                "STRESS {phase}: {turns} turns, {blocks} blocks in {seconds} s, late {}, slowest turn {} ms, load {:.0}%, peak {loudest:.2}, profiles {}, errors {}",
                bus.slots[slot].missed.load(Relaxed) - missed,
                slowest.as_millis(),
                m.audio.load(Kind::Input) * 100.0,
                m.settings.input.profiles.len(),
                m.chain[1].errors.len()
            );
            assert!(blocks as f32 > seconds as f32 * 95.0, "the sound stood still");
        }
    }

    /// A long random life. Nothing may hang, crash or leave settings that make no sense.
    #[test]
    fn a_monkey_at_the_wheel() {
        for (view, mut n) in [("main", 1u32), ("mic", 22), ("ten", 333), ("empty", 4444), ("settings", 55555)] {
            let mut m = SimpleEq::new(true, view);
            let v = m.graph.view(40.0, 46.0, 780.0, 440.0);
            for _ in 0..2_000 {
                let mut next = |limit: u32| {
                    n ^= n << 13;
                    n ^= n >> 17;
                    n ^= n << 5;
                    n % limit
                };
                let at = (next(860) as f32, next(540) as f32);
                let (what, fine, small) = (next(30), next(2) == 0, next(20) as usize);
                let p = m.settings[m.kind].profile_mut();
                match what {
                    0..=3 => m.graph.press(&v, p, at),
                    4..=8 => m.graph.drag_to(&v, p, at, fine),
                    9 => m.graph.release(),
                    10..=12 => m.graph.double_click(&v, p, at),
                    13 => m.graph.wheel(&v, p, at, small as f32 - 10.0),
                    14 => m.graph.step(p, crate::graph::Step::Up, fine),
                    15 => m.remove_point(),
                    17 => m.select_profile(small),
                    18 => m.new_profile(),
                    19 => m.duplicate_profile(),
                    20 => m.delete_profile(),
                    22 | 23 => m.step_history(fine),
                    24 => m.show_kind(Kind::ALL[small % 2]),
                    25 => m.toggle_hearing(),
                    26 => m.rename_profile(["Я", "", "a\tb"][small % 3]),
                    27 => m.add_ten_points(),
                    _ => m.commit(),
                }
                if small == 0 {
                    step(&mut m);
                }
                for kind in Kind::ALL {
                    let t = &m.settings[kind];
                    assert!(t.active < t.profiles.len());
                    let mut slots: Vec<u32> = t.profile().bands.iter().map(|b| b.slot).collect();
                    slots.sort();
                    slots.dedup();
                    assert_eq!(slots.len(), t.profile().bands.len());
                    for b in &t.profile().bands {
                        assert!((20.0..=20_000.0).contains(&b.freq) && b.gain_db.abs() <= 30.0 && b.q > 0.0, "{b:?}");
                    }
                }
            }
        }
    }
}
