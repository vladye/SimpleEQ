//! Colours and measures of the window, from `design.json`.
//!
//! They are built in. A program made by `fast.ps1` also watches the file and shows every change at
//! once, and it starts anew by itself when `fast.ps1` has made a newer one.

use serde::Deserialize;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, Deserialize)]
#[serde(try_from = "String")]
pub struct Hex(pub u32);

impl TryFrom<String> for Hex {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        let digits = s.strip_prefix('#').filter(|d| d.len() == 6);
        digits.and_then(|d| u32::from_str_radix(d, 16).ok()).map(Self).ok_or(format!("{s} is no colour like #1A2B3C"))
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Colors {
    pub stage: Hex,
    pub frame: Hex,
    pub raised: Hex,
    pub hover: Hex,
    pub press: Hex,
    pub pill: Hex,
    pub line: Hex,
    pub edge: Hex,
    pub grid: Hex,
    pub zero: Hex,
    pub ink: Hex,
    pub on_ink: Hex,
    pub muted: Hex,
    pub faint: Hex,
    pub off: Hex,
    pub after: Hex,
    pub added: Hex,
    pub before: Hex,
    pub warn: Hex,
    pub bad: Hex,
    /// Switches that are on, the chosen point and the most important button.
    pub accent: Hex,
    pub on_accent: Hex,
}

/// Sizes of the letters.
#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    /// Numbers at the edges of the graph.
    pub scale: f32,
    pub small: f32,
    pub body: f32,
    /// Name of the profile and of a side page.
    pub name: f32,
    pub title: f32,
    /// The number below the big dial.
    pub gain: f32,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Curve {
    pub line: f32,
    pub sound: f32,
    /// Radius of a point.
    pub point: f32,
}

/// Measures for one class of window size.
#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measures {
    pub bar: f32,
    pub tools: f32,
    pub side: f32,
    pub pad: f32,
    pub deck: f32,
    pub detail: f32,
    pub profile: f32,
    pub card: f32,
    pub dial: f32,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    pub night: Colors,
    pub day: Colors,
    pub text: Text,
    pub curve: Curve,
    pub small: Measures,
    pub normal: Measures,
    pub large: Measures,
}

fn built_in() -> Design {
    serde_json::from_str(include_str!("design.json")).expect("design.json is checked by a test")
}

thread_local! {
    static NOW: RefCell<Rc<Design>> = RefCell::new(Rc::new(built_in()));
}

pub fn design() -> Rc<Design> {
    NOW.with_borrow(Rc::clone)
}

pub fn text() -> Text {
    NOW.with_borrow(|d| d.text)
}

/// Only in programs made by `fast.ps1`: where the design file is.
const FILE: Option<&str> = option_env!("SIMPLEEQ_LIVE");

/// Watches the design file and the program itself for something newer.
pub struct Live {
    file: PathBuf,
    program: PathBuf,
    seen: [Option<SystemTime>; 2],
    looked: Instant,
}

#[derive(PartialEq, Debug)]
pub enum Newer {
    Design,
    /// The file has a mistake, and the present design stays.
    Wrong(String),
    Program,
}

impl Live {
    pub fn start() -> Option<Self> {
        let (file, program) = (PathBuf::from(FILE?), std::env::current_exe().ok()?);
        let mut live = Self { file, program, seen: [None; 2], looked: Instant::now() };
        live.seen[1] = changed(&live.program);
        Some(live)
    }

    pub fn look(&mut self) -> Option<Newer> {
        if self.looked.elapsed() < Duration::from_millis(150) {
            return None;
        }
        self.looked = Instant::now();
        let program = changed(&self.program);
        // While it is still being copied, nobody else may write to it.
        if program.is_some()
            && program != self.seen[1]
            && std::fs::OpenOptions::new().append(true).open(&self.program).is_ok()
        {
            self.seen[1] = program;
            return Some(Newer::Program);
        }
        let file = changed(&self.file);
        if file.is_none() || file == self.seen[0] {
            return None;
        }
        let text = std::fs::read_to_string(&self.file).ok().filter(|t| !t.trim().is_empty())?;
        self.seen[0] = file;
        match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
            Ok(design) => {
                NOW.set(Rc::new(design));
                Some(Newer::Design)
            }
            Err(e) => Some(Newer::Wrong(format!("design.json: {e}"))),
        }
    }
}

fn changed(file: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(file).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_design_file_is_complete() {
        let d = built_in();
        for m in [d.small, d.normal, d.large] {
            assert!(m.side < 400.0 && m.detail < 400.0 && m.card >= 52.0);
        }
    }

    #[test]
    fn a_change_is_seen_and_a_mistake_does_no_harm() {
        let dir = std::env::temp_dir().join(format!("simpleeq-design-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, program) = (dir.join("design.json"), dir.join("program"));
        std::fs::write(&program, "1").unwrap();
        let long_ago = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        let mut live = Live { file: file.clone(), seen: [None, changed(&program)], program, looked: long_ago };
        let look = |live: &mut Live| {
            live.looked = long_ago;
            live.look()
        };
        assert_eq!(look(&mut live), None, "no file, no change");
        std::fs::write(&file, include_str!("design.json").replace("\"body\": 13", "\"body\": 17")).unwrap();
        assert_eq!(look(&mut live), Some(Newer::Design));
        assert_eq!((text().body, look(&mut live)), (17.0, None));
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&file, "{ \"night\": 5 }").unwrap();
        assert!(matches!(look(&mut live), Some(Newer::Wrong(_))));
        assert_eq!(text().body, 17.0);
        std::fs::write(&live.program, "22").unwrap();
        assert_eq!(look(&mut live), Some(Newer::Program));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
