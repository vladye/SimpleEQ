//! Looks on GitHub for a newer SimpleEQ and knows what changed in each version.
//!
//! A release carries one file, `SimpleEQ.exe`. SimpleEQ asks GitHub which release is the latest and what
//! the SHA-256 of that file is, reads what changed from `docs/news.json` of that version, and fetches
//! the program itself when the user presses Update. That is all SimpleEQ ever does on the internet. The
//! requests say nothing about the user or the PC.

use crate::audio::wide;
use crate::i18n::{Language, language};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

const HOST: &str = "github.com";
/// Tells the version of the latest release and the SHA-256 of its files.
const API: &str = "api.github.com";
const LATEST: &str = "/repos/vladye/SimpleEQ/releases/latest";
/// The files of the repository as they were at a version.
const RAW: &str = "raw.githubusercontent.com";
/// The only file of a release.
const PROGRAM: &str = "SimpleEQ.exe";
/// More than this is not our answer.
const MAX_NEWS: usize = 256 * 1024;
const MAX_PROGRAM: usize = 64 * 1024 * 1024;

const DAY: Duration = Duration::from_secs(24 * 3600);
/// After a failure, for example because the PC has only just started.
const SOON: Duration = Duration::from_secs(15 * 60);

type Version = [u32; 3];

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    version: Version,
    /// In the order of `Language`.
    changes: [Vec<String>; 3],
}

fn name(version: Version) -> String {
    let [a, b, c] = version;
    format!("{a}.{b}.{c}")
}

impl Release {
    pub fn name(&self) -> String {
        name(self.version)
    }

    /// What changed, in the language of the window.
    pub fn changes(&self) -> &[String] {
        &self.changes[language() as usize]
    }
}

fn version(s: &str) -> Option<Version> {
    let mut parts = s.split('.').map(|p| p.parse().ok());
    let v = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(v)
}

fn own_version() -> Version {
    version(env!("CARGO_PKG_VERSION")).unwrap_or_default()
}

/// Newest first. `None` when the text is not a list of versions.
fn parse(text: &str) -> Option<Vec<Release>> {
    let list: serde_json::Value = serde_json::from_str(text).ok()?;
    let read = |v: &serde_json::Value| -> Option<Release> {
        let lines = |code: &str| -> Option<Vec<String>> {
            let all = v[code].as_array()?.iter().filter_map(|l| l.as_str());
            let clean = |l: &str| l.chars().filter(|c| !c.is_control()).take(300).collect();
            Some(all.take(12).map(clean).collect())
        };
        let mut changes: [Vec<String>; 3] = Default::default();
        for (language, code, _) in Language::ALL {
            changes[language as usize] = lines(code)?;
        }
        Some(Release { version: version(v["version"].as_str()?)?, changes })
    };
    let mut all: Vec<Release> = list.as_array()?.iter().take(100).filter_map(read).collect();
    all.sort_by_key(|r| std::cmp::Reverse(r.version));
    (!all.is_empty()).then_some(all)
}

/// What GitHub tells about the latest release: its version and the SHA-256 of its program.
#[derive(Clone, Debug, PartialEq)]
struct Published {
    version: Version,
    /// 64 hex digits, lower case.
    sum: String,
}

/// `None` unless the answer names a version and a whole SHA-256 of `SimpleEQ.exe`.
fn published(text: &str) -> Option<Published> {
    let answer: serde_json::Value = serde_json::from_str(text).ok()?;
    let version = version(answer["tag_name"].as_str()?.strip_prefix('v')?)?;
    let program = answer["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(PROGRAM))?;
    let sum = program["digest"].as_str()?.strip_prefix("sha256:")?.to_ascii_lowercase();
    (sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit())).then_some(Published { version, sum })
}

/// The latest release, and the versions after this one with what changed in them.
type Found = (Published, Vec<Release>);

/// The versions after this one up to `latest`, the newest first. The latest is there even when
/// nothing is known about it.
fn newer(mut news: Vec<Release>, latest: Version) -> Vec<Release> {
    news.retain(|r| r.version > own_version() && r.version <= latest);
    if latest > own_version() && news.first().is_none_or(|r| r.version != latest) {
        news.insert(0, Release { version: latest, changes: Default::default() });
    }
    news
}

/// Asks GitHub for the latest release and, when it is newer, for what changed since this version.
fn look() -> Option<Found> {
    let text = |host: &str, path: &str| fetch(host, path, MAX_NEWS, None).and_then(|b| String::from_utf8(b).ok());
    let published = published(&text(API, LATEST)?)?;
    let news = if published.version > own_version() {
        let file = format!("/vladye/SimpleEQ/v{}/docs/news.json", name(published.version));
        text(RAW, &file).and_then(|t| parse(&t)).unwrap_or_default()
    } else {
        Vec::new()
    };
    let news = newer(news, published.version);
    Some((published, news))
}

/// The versions up to this one, from inside the program.
pub fn own_news() -> Vec<Release> {
    let mut all = parse(include_str!("../../../docs/news.json")).unwrap_or_default();
    all.retain(|r| r.version <= own_version());
    all
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Unknown,
    Asking,
    Latest,
    Newer,
    Failed,
}

/// How far the download is, in bytes.
#[derive(Default)]
pub struct Progress {
    done: AtomicU64,
    total: AtomicU64,
}

impl Progress {
    /// 0 to 1, or 0 while the size is not known.
    pub fn part(&self) -> f32 {
        let total = self.total.load(Relaxed);
        if total == 0 { 0.0 } else { (self.done.load(Relaxed) as f32 / total as f32).min(1.0) }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Trouble {
    /// No answer, or it broke off.
    Download,
    /// The file is not the one that was published.
    Damaged,
    /// The folder of the program cannot be written to.
    Folder,
}

pub enum Install {
    Idle,
    Loading(Arc<Progress>),
    /// The new program is in place; it only has to be started.
    Ready,
    Failed(Trouble),
}

pub struct Updates {
    pub install: Install,
    installed: Option<Receiver<Result<(), Trouble>>>,
    state: State,
    newer: Vec<Release>,
    /// What the Update button fetches. Without it there is nothing to compare the file with.
    published: Option<Published>,
    answer: Option<Receiver<Option<Found>>>,
    asked: Option<Instant>,
}

impl Updates {
    pub fn new() -> Self {
        Self {
            install: Install::Idle,
            installed: None,
            state: State::Unknown,
            newer: Vec::new(),
            published: None,
            answer: None,
            asked: None,
        }
    }

    pub fn state(&self) -> State {
        if self.answer.is_some() { State::Asking } else { self.state }
    }

    /// All versions after this one, the newest first.
    pub fn newer(&self) -> &[Release] {
        &self.newer
    }

    /// Downloads the newest version and puts it in place of this program.
    pub fn install(&mut self) {
        let newest = self.newer.first().map(|r| r.version);
        let Some(published) = self.published.clone().filter(|p| Some(p.version) == newest) else { return };
        if self.installed.is_some() {
            return;
        }
        let progress = Arc::new(Progress::default());
        self.install = Install::Loading(progress.clone());
        let (tx, rx) = channel();
        self.installed = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(download(&published, &progress).and_then(|program| {
                let exe = std::env::current_exe().map_err(|_| Trouble::Folder)?;
                put_in_place(&exe, &program).map_err(|_| Trouble::Folder)
            }));
        });
    }

    /// Call often. With `auto` it asks once a day by itself.
    pub fn poll(&mut self, auto: bool) {
        match self.installed.as_ref().map(Receiver::try_recv) {
            Some(Err(TryRecvError::Empty)) | None => {}
            Some(result) => {
                self.installed = None;
                self.install = match result.unwrap_or(Err(Trouble::Download)) {
                    Ok(()) => Install::Ready,
                    Err(trouble) => Install::Failed(trouble),
                };
            }
        }
        match self.answer.as_ref().map(Receiver::try_recv) {
            Some(Ok(Some((published, news)))) => {
                self.published = Some(published);
                self.learn(Some(news));
            }
            Some(Ok(None) | Err(TryRecvError::Disconnected)) => self.learn(None),
            Some(Err(TryRecvError::Empty)) => return,
            None => {}
        }
        let pause = if self.state == State::Failed { SOON } else { DAY };
        if auto && self.asked.is_none_or(|t| t.elapsed() > pause) {
            self.ask();
        }
    }

    pub fn ask(&mut self) {
        if self.answer.is_some() {
            return;
        }
        self.asked = Some(Instant::now());
        let (tx, rx) = channel();
        self.answer = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(look());
        });
    }

    fn learn(&mut self, found: Option<Vec<Release>>) {
        self.answer = None;
        let Some(mut all) = found else {
            self.state = State::Failed; // what was found before stays
            return;
        };
        all.retain(|r| r.version > own_version());
        self.state = if all.is_empty() { State::Latest } else { State::Newer };
        self.newer = all;
    }

    /// For tests and pictures: as if GitHub had answered this.
    pub fn pretend(&mut self, text: &str) {
        self.learn(parse(text));
    }
}

/// The file of exactly that version, so that it is the one the SHA-256 was told for.
fn download(published: &Published, progress: &Progress) -> Result<Vec<u8>, Trouble> {
    let file = format!("/vladye/SimpleEQ/releases/download/v{}/{PROGRAM}", name(published.version));
    let program = fetch(HOST, &file, MAX_PROGRAM, Some(progress)).ok_or(Trouble::Download)?;
    if is_published(&program, &published.sum) { Ok(program) } else { Err(Trouble::Damaged) }
}

/// Whether `program` is a Windows program with the published SHA-256.
fn is_published(program: &[u8], sum: &str) -> bool {
    program.starts_with(b"MZ") && sha256(program).is_some_and(|got| got == sum)
}

fn sha256(data: &[u8]) -> Option<String> {
    let mut out = [0u8; 32];
    let size = u32::try_from(data.len()).ok()?;
    // SAFETY: both buffers are as long as stated; the algorithm is a constant of Windows.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null(), 0, data.as_ptr(), size, out.as_mut_ptr(), 32) };
    (status == 0).then(|| out.iter().map(|b| format!("{b:02x}")).collect())
}

fn beside(exe: &Path, ending: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(ending);
    name.into()
}

/// A program that runs cannot be overwritten, but it can be renamed. The path stays the same,
/// so shortcuts and the start with Windows go on working.
fn put_in_place(exe: &Path, program: &[u8]) -> std::io::Result<()> {
    let (new, old) = (beside(exe, ".new"), beside(exe, ".old"));
    let result = std::fs::write(&new, program).and_then(|()| {
        let _ = std::fs::remove_file(&old);
        std::fs::rename(exe, &old)?;
        std::fs::rename(&new, exe).inspect_err(|_| {
            let _ = std::fs::rename(&old, exe);
        })
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    result
}

const PREVIOUS: &str = "SIMPLEEQ_PREVIOUS";
/// Last arguments of a program that takes the place of another: page, then the window on the screen.
pub const AT: &str = "--at";
static RESTART: OnceLock<Vec<String>> = OnceLock::new();

/// Starts the program at this path again once this one has closed everything, with more arguments.
pub fn restart_at_the_end(more: Vec<String>) {
    let _ = RESTART.set(more);
}

/// The last thing the program does.
pub fn at_the_end() {
    let Some(more) = RESTART.get() else { return };
    if let Ok(exe) = std::env::current_exe() {
        let args = std::env::args().skip(1).take_while(|a| a != AT).filter(|a| a != "--tray");
        let _ =
            std::process::Command::new(exe).args(args).args(more).env(PREVIOUS, std::process::id().to_string()).spawn();
    }
}

/// After a restart: waits until the old program is gone, then removes its file. True after an update.
pub fn at_the_start() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    let Some(id) = std::env::var(PREVIOUS).ok().and_then(|v| v.parse().ok()) else { return false };
    // SAFETY: the handle is checked and closed; the wait has an end.
    unsafe {
        let old = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
        if !old.is_null() {
            WaitForSingleObject(old, 15_000);
            CloseHandle(old);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(beside(&exe, ".old"));
    }
    // One that only makes room for another build says where its window was.
    !std::env::args().any(|a| a == AT)
}

struct Handle(*mut c_void);
impl Handle {
    fn new(h: *mut c_void) -> Option<Self> {
        (!h.is_null()).then_some(Self(h))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// A plain HTTPS GET with the means of Windows, which also knows the user's proxy.
fn fetch(host: &str, path: &str, most: usize, progress: Option<&Progress>) -> Option<Vec<u8>> {
    let (agent, host, verb, path) = (wide("SimpleEQ"), wide(host), wide("GET"), wide(path));
    // SAFETY: all strings and buffers outlive the calls that use them, sizes match the
    // buffers, and the handles are closed in reverse order.
    unsafe {
        let session = Handle::new(WinHttpOpen(agent.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 10_000);
        let server = Handle::new(WinHttpConnect(session.0, host.as_ptr(), 443, 0))?;
        let flags = WINHTTP_FLAG_SECURE;
        let request =
            Handle::new(WinHttpOpenRequest(server.0, verb.as_ptr(), path.as_ptr(), null(), null(), null(), flags))?;
        if WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
        {
            return None;
        }
        let (mut status, mut size) = (0u32, 4u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        let to = (&raw mut status).cast();
        if WinHttpQueryHeaders(request.0, what, null(), to, &mut size, null_mut()) == 0 || status != 200 {
            return None;
        }
        let mut length = 0u32;
        size = 4;
        let what = WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER;
        let to = (&raw mut length).cast();
        let known = WinHttpQueryHeaders(request.0, what, null(), to, &mut size, null_mut()) != 0;
        if let (true, Some(p)) = (known, progress) {
            p.total.store(length.into(), Relaxed);
        }
        let mut all = Vec::new();
        let mut part = [0u8; 16_384];
        loop {
            let mut got = 0;
            if WinHttpReadData(request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut got) == 0 {
                return None;
            }
            if got == 0 {
                // A connection that breaks off looks like the end of the file.
                return (!known || all.len() == length as usize).then_some(all);
            }
            all.extend_from_slice(&part[..got as usize]);
            if all.len() > most {
                return None;
            }
            if let Some(p) = progress {
                p.done.store(all.len() as u64, Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_version_has_news_in_every_language() {
        let all = own_news();
        assert_eq!(all[0].version, own_version(), "docs/news.json does not start with this version");
        for r in &all {
            let n = r.changes[0].len();
            assert!(n > 0 && r.changes.iter().all(|c| c.len() == n), "{} is not complete", r.name());
        }
    }

    #[test]
    fn only_newer_versions_count() {
        let entry = |v: &str| format!(r#"{{"version":"{v}","uk":["а"],"en":["b"],"ru":["в"]}}"#);
        let mut u = Updates::new();
        u.pretend(&format!("[{},{},{}]", entry("0.0.9"), entry("99.0.2"), entry("99.0.10")));
        assert_eq!(u.state(), State::Newer);
        assert_eq!(u.newer().iter().map(Release::name).collect::<Vec<_>>(), ["99.0.10", "99.0.2"]);
        // A failed check later does not make people forget it.
        u.pretend("<html>");
        assert_eq!((u.state(), u.newer().len()), (State::Failed, 2));
        u.pretend(&format!("[{}]", entry(env!("CARGO_PKG_VERSION"))));
        assert_eq!((u.state(), u.newer().len()), (State::Latest, 0));
    }

    #[test]
    fn only_the_published_file_is_accepted() {
        assert_eq!(sha256(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let program = b"MZ program";
        let sum = sha256(program).unwrap();
        assert!(is_published(program, &sum));
        assert!(!is_published(b"MZ other", &sum));
        assert!(!is_published(program, "") && !is_published(program, &sum[..63]));
        let page = b"<html>";
        assert!(!is_published(page, &sha256(page).unwrap()), "not a program");
    }

    /// What GitHub answers about a release, cut down to what is read.
    fn answer(tag: &str, files: &[(&str, &str)]) -> String {
        let files: Vec<_> = files.iter().map(|(n, d)| format!(r#"{{"name":"{n}","size":1,"digest":{d}}}"#)).collect();
        format!(r#"{{"tag_name":"{tag}","draft":false,"body":"text","assets":[{}]}}"#, files.join(","))
    }

    #[test]
    fn the_latest_release_is_read_with_care() {
        let sum = "0123456789abcdef".repeat(4);
        let (lower, upper) = (format!(r#""sha256:{sum}""#), format!(r#""sha256:{}""#, sum.to_uppercase()));
        let good = Some(Published { version: [9, 8, 7], sum: sum.clone() });
        let source = ("Source.zip", r#""sha256:00""#);
        assert_eq!(published(&answer("v9.8.7", &[source, (PROGRAM, &lower)])), good);
        assert_eq!(published(&answer("v9.8.7", &[(PROGRAM, &upper)])), good, "always lower case");
        // Another file with a good sum is not the program.
        assert_eq!(published(&answer("v9.8.7", &[("SimpleEQ-9.8.7-x64.exe", &lower), ("simpleeq.exe", &lower)])), None);
        assert_eq!(published(&answer("v9.8.7", &[])), None);
        let short = format!(r#""sha256:{}""#, &sum[..63]);
        let other = format!(r#""sha512:{sum}""#);
        let letters = format!(r#""sha256:{}""#, "g".repeat(64));
        for digest in [short.as_str(), other.as_str(), letters.as_str(), "null", "7", r#""""#] {
            assert_eq!(published(&answer("v9.8.7", &[(PROGRAM, digest)])), None, "{digest}");
        }
        for tag in ["9.8.7", "v9.8", "v9.8.x", "latest", ""] {
            assert_eq!(published(&answer(tag, &[(PROGRAM, &lower)])), None, "{tag}");
        }
        for text in ["", "null", "[]", "{}", "<html>", r#"{"tag_name":7}"#, r#"{"tag_name":"v9.8.7","assets":{}}"#] {
            assert_eq!(published(text), None, "{text}");
        }
    }

    #[test]
    fn the_latest_version_shows_even_without_its_news() {
        let own = own_version();
        let entry = |version: Version| Release { version, changes: [vec!["a".into()], vec![], vec![]] };
        let (next, far) = ([own[0], own[1], own[2] + 1], [own[0] + 1, 0, 0]);
        let names = |all: Vec<Release>| all.iter().map(|r| r.version).collect::<Vec<_>>();
        assert!(newer(vec![entry(own)], own).is_empty(), "nothing newer is out");
        assert!(newer(Vec::new(), [0, 0, 1]).is_empty());
        // News that could not be read, or that stop before the latest version.
        let alone = newer(Vec::new(), far);
        assert_eq!((alone.len(), alone[0].version, alone[0].changes().len()), (1, far, 0));
        assert_eq!(names(newer(vec![entry(next), entry(own)], far)), [far, next]);
        // What the file tells about later versions is not out yet.
        assert_eq!(names(newer(vec![entry(far), entry(next), entry(own)], next)), [next]);
    }

    #[test]
    fn the_new_program_takes_the_place_of_the_old() {
        let dir = std::env::temp_dir().join(format!("simpleeq-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("SimpleEQ.exe");
        std::fs::write(&exe, "one").unwrap();
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        for (now, before) in [("two", "one"), ("three", "two")] {
            put_in_place(&exe, now.as_bytes()).unwrap();
            assert_eq!((read(&exe).as_str(), read(&beside(&exe, ".old")).as_str()), (now, before));
        }
        // Without a program to replace nothing may stay behind.
        let missing = dir.join("Missing.exe");
        assert!(put_in_place(&missing, b"x").is_err());
        assert!(!missing.exists() && !beside(&missing, ".new").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn strange_answers_do_no_harm() {
        for text in ["", "null", "{}", "[]", "[1]", r#"[{"version":"1.2"}]"#, r#"[{"version":"9.9.9","en":[]}]"#] {
            assert_eq!(parse(text), None, "{text}");
        }
        assert_eq!((version("1.2.3"), version("1.2.3.4"), version("1.2.x")), (Some([1, 2, 3]), None, None));
        let long = format!(r#"[{{"version":"9.9.9","uk":["{0}"],"en":["a\u0007b"],"ru":[]}}]"#, "я".repeat(5_000));
        let r = parse(&long).unwrap();
        assert_eq!((r[0].changes[0][0].chars().count(), r[0].changes[1][0].as_str()), (300, "ab"));
    }

    #[test]
    #[ignore = "needs the internet"]
    fn github_answers() {
        let text = String::from_utf8(fetch(API, LATEST, MAX_NEWS, None).expect("no answer")).unwrap();
        let latest = published(&text).expect("a release with SimpleEQ.exe and its SHA-256");
        assert!(latest.version >= [1, 0, 0], "{latest:?}");
        // What changed is read from the repository as it was at that version.
        let file = format!("/vladye/SimpleEQ/v{}/docs/news.json", name(latest.version));
        let news = String::from_utf8(fetch(RAW, &file, MAX_NEWS, None).expect("no news")).unwrap();
        assert_eq!(parse(&news).expect("a list of versions")[0].version, latest.version);
        assert!(fetch(RAW, "/vladye/SimpleEQ/v1.0.0/docs/nothing", 1024, None).is_none());
        assert!(fetch(HOST, "/vladye/SimpleEQ/releases/download/v1.0.0/nothing", 1024, None).is_none());
        let progress = Progress::default();
        let program = download(&latest, &progress).expect("the published program");
        assert!(program.len() > 5_000_000 && progress.part() == 1.0);
        let wrong = Published { sum: "0".repeat(64), ..latest };
        assert_eq!(download(&wrong, &Progress::default()), Err(Trouble::Damaged));
    }
}
