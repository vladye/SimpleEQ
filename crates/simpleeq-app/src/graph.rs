//! What the big graph shows and how it answers to the hand, without drawing anything.

use crate::i18n::t;
use crate::spectrum::{Analyzer, FLOOR_DB};
use simpleeq_core::biquad::FilterKind;
use simpleeq_core::bus::Slot;
use simpleeq_core::model::{Band, GAIN_RANGE_DB, MAX_Q, MIN_Q, Profile};
use std::time::{Duration, Instant};

pub const LO: f32 = 20.0;
pub const HI: f32 = 20_000.0;
/// How near to a point counts as on it.
const GRAB: f32 = 16.0;
const RATE: f64 = 48_000.0;

pub type Point = (f32, f32);

/// The kinds of points to choose from. A point of another kind, from an older version or a file, keeps it.
pub fn kinds(now: FilterKind) -> Vec<FilterKind> {
    use FilterKind::*;
    let mut all = vec![Peak, LowShelf, HighShelf, HighPass, LowPass];
    if !all.contains(&now) {
        all.push(now);
    }
    all
}

pub fn kind_name(k: FilterKind) -> &'static str {
    match k {
        FilterKind::Peak => t("Дзвін", "Bell", "Колокол"),
        FilterKind::LowShelf => t("Полиця низу", "Low shelf", "Полка низа"),
        FilterKind::HighShelf => t("Полиця верху", "High shelf", "Полка верха"),
        FilterKind::LowPass => t("Зріз верху", "Low-pass", "Срез верха"),
        FilterKind::HighPass => t("Зріз низу", "High-pass", "Срез низа"),
        FilterKind::BandPass => t("Смуга", "Band-pass", "Полоса"),
        FilterKind::Notch => t("Виріз", "Notch", "Вырез"),
        FilterKind::AllPass => t("Фазовий", "All-pass", "Фазовый"),
    }
}

/// Place of the plot in the window and its scale.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct View {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    /// Top and bottom of the scale in dB.
    pub range: f32,
}

impl View {
    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }
    pub fn x(&self, f: f32) -> f32 {
        self.left + (f / LO).ln() / (HI / LO).ln() * self.width
    }
    pub fn freq(&self, x: f32) -> f32 {
        LO * (HI / LO).powf((x - self.left) / self.width)
    }
    pub fn y(&self, db: f32) -> f32 {
        self.top + self.height * 0.5 * (1.0 - db / self.range)
    }
    pub fn db(&self, y: f32) -> f32 {
        (1.0 - (y - self.top) / (self.height * 0.5)) * self.range
    }
    pub fn node(&self, b: &Band) -> Point {
        let y = if b.kind.uses_gain() { b.gain_db } else { 0.0 };
        (self.x(b.freq.clamp(LO, HI)), self.y(y.clamp(-self.range, self.range)))
    }
    fn holds(&self, at: Point, more: f32) -> bool {
        (self.left - more..=self.left + self.width + more).contains(&at.0)
            && (self.top - more..=self.bottom() + more).contains(&at.1)
    }
    /// Even steps from left to right.
    fn columns(&self, step: f32) -> Vec<f32> {
        let n = (self.width / step).max(2.0) as usize;
        (0..n).map(|i| self.left + i as f32 / (n - 1) as f32 * self.width).collect()
    }
    /// Frequencies with a line, and whether they get a number.
    pub fn frequencies() -> [(f32, bool); 16] {
        [
            (30.0, false),
            (40.0, false),
            (50.0, true),
            (70.0, false),
            (100.0, true),
            (200.0, true),
            (300.0, false),
            (500.0, true),
            (700.0, false),
            (1e3, true),
            (2e3, true),
            (3e3, false),
            (5e3, true),
            (7e3, false),
            (1e4, true),
            (15e3, false),
        ]
    }
    /// Levels with a line, in dB.
    pub fn levels(&self) -> Vec<f32> {
        let step = if self.range > 20.0 {
            10.0
        } else if self.range > 13.0 {
            6.0
        } else {
            4.0
        };
        let n = (self.range / step) as i32;
        (-n..=n).map(|i| i as f32 * step).collect()
    }
}

/// Decides when the live parts of the window are drawn. While nothing moves in them, a few times a
/// second are enough to see that this is still so, and a sound that sets in shows by its level at once.
pub struct Pace {
    quiet_since: Option<Instant>,
    drawn: Instant,
    /// How loud it was at the last picture without anything to see.
    level: f32,
}

impl Pace {
    /// How long everything is drawn after the last movement, and how often after that.
    const SETTLE: Duration = Duration::from_millis(400);
    const SLOW: Duration = Duration::from_millis(150);

    pub fn new() -> Self {
        Self { quiet_since: None, drawn: Instant::now(), level: 0.0 }
    }

    /// `still`: the last picture had nothing in it that moves. `peak`: the sound now, 1 is full scale.
    pub fn draws(&mut self, still: bool, peak: f32, now: Instant) -> bool {
        if !still {
            self.quiet_since = None;
        }
        let asleep = still && now.duration_since(*self.quiet_since.get_or_insert(now)) >= Self::SETTLE;
        let louder = peak > self.level * 2.0 + 1e-5;
        if asleep && !louder && now.duration_since(self.drawn) < Self::SLOW {
            return false;
        }
        self.level = if asleep && !louder { self.level.max(peak) } else { peak };
        self.drawn = now;
        true
    }
}

#[derive(Clone, Copy)]
struct Drag {
    slot: u32,
    /// Between the point and the pointer, so the point does not jump when it is grabbed.
    offset: Point,
    last: Point,
}

pub struct Graph {
    /// Slot of the chosen point.
    pub selected: Option<u32>,
    drag: Option<Drag>,
    range: f32,
    analyzer: Analyzer,
    /// The scale is on its way, and the last picture of the sound had something in it.
    scaling: bool,
    sounding: bool,
}

/// A step with the keyboard.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
}

/// Lines of the live sound, from left to right.
pub struct Sound {
    pub before: Vec<Point>,
    pub after: Vec<Point>,
}

impl Graph {
    pub fn new() -> Self {
        Self { selected: None, drag: None, range: 12.0, analyzer: Analyzer::new(), scaling: false, sounding: true }
    }

    /// The scale widens for big boosts, but never while a point is being dragged.
    /// Moves there smoothly, `dt` in seconds. Returns whether it is still on its way.
    pub fn follow_scale(&mut self, profile: &Profile, dt: f32) -> bool {
        if self.drag.is_some() {
            self.scaling = false;
            return false;
        }
        let top = profile.bands.iter().map(|b| b.gain_db.abs()).fold(0.0, f32::max);
        let want = [12.0, 18.0, GAIN_RANGE_DB].into_iter().find(|r| top <= r - 1.0).unwrap_or(GAIN_RANGE_DB);
        self.range += (want - self.range) * (1.0 - (-dt * 22.0).exp());
        if (want - self.range).abs() < 0.05 {
            self.range = want;
        }
        self.scaling = self.range != want;
        self.scaling
    }

    /// Nothing in the graph moves by itself: no sound to see, and nothing on its way.
    pub fn is_still(&self) -> bool {
        !self.sounding && !self.scaling && self.drag.is_none()
    }

    pub fn view(&self, left: f32, top: f32, width: f32, height: f32) -> View {
        View { left, top, width: width.max(1.0), height: height.max(1.0), range: self.range }
    }

    /// Smoothed loudness before and after SimpleEQ in dB.
    pub fn loudness(&self) -> [f32; 2] {
        self.analyzer.loudness
    }

    pub fn dragging(&self) -> Option<u32> {
        self.drag.map(|d| d.slot)
    }

    /// Slot of the point under the pointer.
    pub fn hit(&self, v: &View, profile: &Profile, at: Point) -> Option<u32> {
        let distance = |b: &Band| {
            let n = v.node(b);
            (n.0 - at.0).hypot(n.1 - at.1)
        };
        let near = profile.bands.iter().map(|b| (b.slot, distance(b))).filter(|(_, d)| *d < GRAB);
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(s, _)| s)
    }

    /// The left button goes down: takes the point there, or lets go of the chosen one.
    pub fn press(&mut self, v: &View, profile: &Profile, at: Point) {
        self.selected = self.hit(v, profile, at);
        self.drag = profile.bands.iter().find(|b| Some(b.slot) == self.selected).map(|b| {
            let n = v.node(b);
            Drag { slot: b.slot, offset: (n.0 - at.0, n.1 - at.1), last: at }
        });
    }

    /// The pointer moves with the button down. `fine` makes small steps.
    pub fn drag_to(&mut self, v: &View, profile: &mut Profile, at: Point, fine: bool) {
        let Some(mut d) = self.drag else { return };
        let Some(b) = profile.bands.iter_mut().find(|b| b.slot == d.slot) else {
            self.drag = None;
            return;
        };
        if at == d.last {
            return;
        }
        if fine {
            let n = v.node(b);
            b.freq = v.freq(n.0 + (at.0 - d.last.0) * 0.2).clamp(LO, HI);
            if b.kind.uses_gain() {
                b.gain_db = v.db(n.1 + (at.1 - d.last.1) * 0.2).clamp(-v.range, v.range);
            }
            let n = v.node(b);
            d.offset = (n.0 - at.0, n.1 - at.1);
        } else {
            b.freq = v.freq(at.0 + d.offset.0).clamp(LO, HI);
            if b.kind.uses_gain() {
                let g = v.db(at.1 + d.offset.1).clamp(-v.range, v.range);
                // Zero is a value people look for, so it is a little sticky.
                b.gain_db = if g.abs() < 0.15 { 0.0 } else { (g * 10.0).round() / 10.0 };
            }
        }
        d.last = at;
        self.drag = Some(d);
    }

    pub fn release(&mut self) {
        self.drag = None;
    }

    /// Adds a point where there is none, and flattens the one that is there.
    pub fn double_click(&mut self, v: &View, profile: &mut Profile, at: Point) {
        self.drag = None;
        if let Some(slot) = self.hit(v, profile, at) {
            if let Some(b) = profile.bands.iter_mut().find(|b| b.slot == slot) {
                b.gain_db = 0.0;
            }
        } else if v.holds(at, 8.0) {
            let f = v.freq(at.0).clamp(LO, HI);
            let g = (v.db(at.1).clamp(-v.range, v.range) * 10.0).round() / 10.0;
            self.selected = profile.add_band(FilterKind::Peak, f, g, 1.0).or(self.selected);
        }
    }

    /// The wheel changes the width of the point under the pointer, or else of the chosen one.
    /// `lines` is positive when turned away from the user.
    pub fn wheel(&mut self, v: &View, profile: &mut Profile, at: Point, lines: f32) {
        let slot = self.hit(v, profile, at).or(self.selected);
        if let Some(b) = profile.bands.iter_mut().find(|b| Some(b.slot) == slot) {
            b.q = (b.q * (lines.clamp(-20.0, 20.0) * 0.16).exp()).clamp(MIN_Q, MAX_Q);
        }
    }

    pub fn step(&mut self, profile: &mut Profile, step: Step, fine: bool) {
        let Some(b) = profile.bands.iter_mut().find(|b| Some(b.slot) == self.selected) else { return };
        let octaves = if fine { 1.0 / 96.0 } else { 1.0 / 12.0 };
        let db = if fine { 0.1 } else { 0.5 };
        match step {
            Step::Left => b.freq = (b.freq * 2f32.powf(-octaves)).clamp(LO, HI),
            Step::Right => b.freq = (b.freq * 2f32.powf(octaves)).clamp(LO, HI),
            Step::Up if b.kind.uses_gain() => b.gain_db = (b.gain_db + db).min(GAIN_RANGE_DB),
            Step::Down if b.kind.uses_gain() => b.gain_db = (b.gain_db - db).max(-GAIN_RANGE_DB),
            _ => {}
        }
    }

    pub fn remove_selected(&mut self, profile: &mut Profile) {
        profile.bands.retain(|b| Some(b.slot) != self.selected);
        self.selected = None;
        self.drag = None;
    }

    /// Reads the live sound and turns it into lines in the plot.
    pub fn sound(&mut self, v: &View, slot: Option<&Slot>, dt: f32) -> Sound {
        let xs = v.columns(3.0);
        let freqs: Vec<f32> = xs.iter().map(|x| v.freq(*x)).collect();
        self.analyzer.update(slot, &freqs, dt.min(0.1));
        self.sounding = self.analyzer.input.iter().chain(&self.analyzer.output).any(|v| *v > FLOOR_DB);
        // Below the top, so that the curve stays easy to see.
        let y = |level: f32| v.bottom() - ((level - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0) * v.height * 0.82;
        // Three-point smoothing takes the teeth off the narrow bins.
        let line = |levels: &[f32]| -> Vec<Point> {
            let last = levels.len() - 1;
            let smooth = |i: usize| (levels[i.saturating_sub(1)] + 2.0 * levels[i] + levels[(i + 1).min(last)]) * 0.25;
            xs.iter().enumerate().map(|(i, x)| (*x, y(smooth(i)))).collect()
        };
        Sound { before: line(&self.analyzer.input), after: line(&self.analyzer.output) }
    }
}

fn line(v: &View, level: impl Fn(f64) -> f64) -> Vec<Point> {
    let limit = v.range * 1.2;
    let at = |x: f32| (x, v.y((level(v.freq(x) as f64) as f32).clamp(-limit, limit)));
    v.columns(2.0).into_iter().map(at).collect()
}

/// What all points together do to one channel, left is 0.
pub fn response(v: &View, profile: &Profile, channel: u32) -> Vec<Point> {
    let on = profile.bands.iter().filter(|b| b.enabled && b.channels & (1 << channel) != 0);
    let filters: Vec<_> = on.map(|b| b.coeffs(RATE)).collect();
    line(v, |f| filters.iter().map(|c| c.response_db(RATE, f)).sum())
}

/// What one point does on its own.
pub fn own_response(v: &View, band: &Band) -> Vec<Point> {
    let c = band.coeffs(RATE);
    line(v, |f| c.response_db(RATE, f))
}

/// Height of the whole curve at a point: shelves sit beside it.
pub fn curve_at(v: &View, profile: &Profile, b: &Band) -> f32 {
    let sum = profile.response_db(RATE, b.freq as f64, (b.channels & 1 == 0) as u32) as f32;
    v.y(sum.clamp(-v.range, v.range))
}

/// Whether left and right are treated differently.
pub fn is_split(profile: &Profile) -> bool {
    profile.bands.iter().any(|b| (b.channels & 1 != 0) != (b.channels & 2 != 0))
}

/// Position of the width slider from 0 to 1. A higher Q is narrower, so it runs the other way round.
pub fn width_of(q: f32) -> f32 {
    1.0 - (q / MIN_Q).ln() / (MAX_Q / MIN_Q).ln()
}

pub fn q_of(width: f32) -> f32 {
    (MIN_Q * ((1.0 - width) * (MAX_Q / MIN_Q).ln()).exp()).clamp(MIN_Q, MAX_Q)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_drawn_while_nothing_moves() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut p = Pace::new();
        // Sound to see: every time.
        assert!((0..20).all(|i| p.draws(false, 0.1, at(i * 16))));
        // It has just gone: still every time, for the last of it to fall.
        assert!((20..40).all(|i| p.draws(true, 0.0, at(i * 16))));
        // Quiet for long: a few times a second.
        let drawn = (100..400).filter(|i| p.draws(true, 0.0, at(i * 16))).count();
        assert!((25..40).contains(&drawn), "{drawn} pictures in 4.8 s");
        // A sound sets in: at once, also before the picture shows it.
        assert!(p.draws(true, 0.05, at(6_401)) && p.draws(false, 0.05, at(6_417)) && p.draws(false, 0.05, at(6_433)));
        // Steady noise too quiet to see does not keep it awake.
        let mut p = Pace::new();
        let drawn = (0..600).filter(|i| p.draws(true, 0.001 + (i % 3) as f32 * 0.0002, at(7_000 + i * 16))).count();
        assert!(drawn < 100, "{drawn} pictures of nothing");
    }

    #[test]
    fn a_graph_without_sound_is_still() {
        let mut g = Graph::new();
        assert!(!g.is_still(), "nobody has looked yet");
        g.sound(&V, None, 0.016);
        assert!(g.is_still());
        let mut p = Profile::default();
        p.add_band(FilterKind::Peak, 1_000.0, 17.0, 1.0);
        assert!(g.follow_scale(&p, 0.016) && !g.is_still(), "the scale is on its way");
        while g.follow_scale(&p, 0.016) {}
        assert!(g.is_still());
        g.press(&V, &p, V.node(&p.bands[0]));
        assert!(!g.is_still(), "a point is held");
    }

    const V: View = View { left: 40.0, top: 46.0, width: 800.0, height: 460.0, range: 12.0 };
    const AT: Point = (440.0, 180.0);

    fn with_a_point() -> (Graph, Profile) {
        let (mut g, mut p) = (Graph::new(), Profile::default());
        g.double_click(&V, &mut p, AT);
        (g, p)
    }

    #[test]
    fn the_scale_goes_both_ways() {
        for f in [20.0, 77.0, 1_000.0, 20_000.0] {
            assert!((V.freq(V.x(f)) / f - 1.0).abs() < 1e-3);
        }
        for db in [-12.0, -3.3, 0.0, 12.0] {
            assert!((V.db(V.y(db)) - db).abs() < 1e-3);
        }
        assert_eq!((V.y(12.0), V.y(-12.0)), (V.top, V.bottom()));
        for q in [MIN_Q, 0.7, 4.0, MAX_Q] {
            assert!((q_of(width_of(q)) / q - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn double_click_adds_a_point_and_then_flattens_it() {
        let (mut g, mut p) = with_a_point();
        let b = &p.bands[0];
        assert!((600.0..700.0).contains(&b.freq) && b.gain_db > 3.0, "{b:?}");
        assert_eq!(g.selected, Some(b.slot));
        g.double_click(&V, &mut p, AT);
        assert_eq!((p.bands.len(), p.bands[0].gain_db), (1, 0.0));
        g.double_click(&V, &mut p, (5.0, 5.0));
        assert_eq!(p.bands.len(), 1, "beside the plot nothing happens");
    }

    #[test]
    fn dragging_moves_a_point_and_nothing_else() {
        let (mut g, mut p) = with_a_point();
        p.add_band(FilterKind::Peak, 5_000.0, -3.0, 1.0);
        let other = p.bands[1].clone();
        let start = p.bands[0].clone();
        g.press(&V, &p, (AT.0 + 6.0, AT.1 + 5.0));
        g.drag_to(&V, &mut p, (AT.0 + 6.0, AT.1 + 5.0), false);
        assert_eq!(p.bands[0], start, "taking hold does not move it");
        g.drag_to(&V, &mut p, (AT.0 + 100.0, AT.1 + 150.0), false);
        let b = p.bands[0].clone();
        assert!(b.freq > 1_300.0 && b.gain_db < -1.5, "{b:?}");
        assert_eq!(p.bands[1], other);
        g.drag_to(&V, &mut p, (AT.0 + 200.0, AT.1 + 150.0), true);
        assert!((1.0..1.3).contains(&(p.bands[0].freq / b.freq)), "Shift makes small steps");
        g.release();
        let after = p.bands[0].clone();
        g.drag_to(&V, &mut p, AT, false);
        assert_eq!(p.bands[0], after, "still dragging after release");
        g.press(&V, &p, (100.0, 400.0));
        assert_eq!((g.selected, g.dragging()), (None, None));
    }

    #[test]
    fn wheel_and_keys_work_on_the_selected_point() {
        let (mut g, mut p) = with_a_point();
        g.wheel(&V, &mut p, AT, 1.0);
        assert!(p.bands[0].q > 1.05);
        let before = p.bands[0].clone();
        g.step(&mut p, Step::Up, false);
        g.step(&mut p, Step::Right, false);
        assert!((p.bands[0].gain_db - before.gain_db - 0.5).abs() < 1e-3 && p.bands[0].freq > before.freq * 1.05);
        g.remove_selected(&mut p);
        assert!(p.bands.is_empty() && g.selected.is_none());
        g.remove_selected(&mut p);
        g.step(&mut p, Step::Up, false);
    }

    #[test]
    fn the_scale_grows_for_big_boosts_but_not_during_a_drag() {
        let (mut g, mut p) = with_a_point();
        p.bands[0].gain_db = 15.0;
        g.drag = Some(Drag { slot: p.bands[0].slot, offset: (0.0, 0.0), last: AT });
        assert!(!g.follow_scale(&p, 0.1));
        assert_eq!(g.range, 12.0);
        g.release();
        while g.follow_scale(&p, 0.016) {}
        assert_eq!(g.range, 18.0);
    }

    #[test]
    fn lines_cover_the_whole_plot() {
        let (mut g, p) = with_a_point();
        for l in [response(&V, &p, 0), own_response(&V, &p.bands[0]), g.sound(&V, None, 0.016).after] {
            assert!(l.len() > 100);
            assert_eq!(l[0].0, V.left);
            assert!((l[l.len() - 1].0 - V.left - V.width).abs() < 0.01);
            assert!(l.iter().all(|p| p.1.is_finite()));
        }
        assert!((curve_at(&V, &p, &p.bands[0]) - AT.1).abs() < 2.0);
        let tiny = View { width: 1.0, height: 1.0, ..V };
        assert!(g.sound(&tiny, None, 0.016).before.iter().all(|p| p.1.is_finite()));
    }
}
