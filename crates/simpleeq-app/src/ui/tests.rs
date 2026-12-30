//! The real window without a screen: input goes in, the settings come out.

use super::desk::Desk;
use super::{Core, prepare, window_options};
use crate::state::{Side, SimpleEq};
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, MouseButton, TestAppContext, point, px};
use simpleeq_core::bus::Kind;
use simpleeq_core::model::{GAIN_RANGE_DB, MAX_Q, MIN_Q};

/// One thing after the other: what a control tells SimpleEQ arrives when the step is over.
fn step(window: AnyWindowHandle, cx: &mut TestAppContext, f: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App)) {
    cx.update_window(window, |_, w, cx| f(w, cx)).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
}

async fn open(view: &'static str, cx: &mut TestAppContext) -> (AnyWindowHandle, Core, Entity<Desk>) {
    let core = cx.new(|_| SimpleEq::new(true, view));
    let inside = core.clone();
    let opened = cx.update(|cx| {
        prepare(&core, cx);
        gpui_kit::open_window(window_options((1180., 740.)), cx, move |window, cx| {
            cx.new(|cx| Desk::new(inside, window, cx))
        })
    });
    let (window, desk) = opened.await.expect("test window");
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    (window, core, desk)
}

#[gpui_kit::test]
async fn every_page_can_be_drawn(cx: &mut TestAppContext) {
    for view in
        ["empty", "main", "mic", "ten", "off", "hear", "folder", "picker", "devices", "headphones", "news", "de-esser"]
    {
        let (window, core, _) = open(view, cx).await;
        for theme in super::theme::THEMES {
            core.update(cx, |m, cx| {
                m.settings.theme = theme.into();
                m.say("text", theme == "day");
                cx.notify();
            });
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        }
    }
}

#[gpui_kit::test]
async fn tabs_and_switches_work(cx: &mut TestAppContext) {
    let (window, core, _) = open("mic", cx).await;
    cx.update_window(window, |_, w, cx| {
        w.click("tab-output", cx);
        assert_eq!(core.read(cx).kind, Kind::Output);
        w.click("power", cx);
        assert!(!core.read(cx).settings.output.enabled && core.read(cx).settings.input.enabled);
        w.click("tab-input", cx);
        let before = core.read(cx).compare[1];
        w.click("compare-row", cx);
        assert_ne!(core.read(cx).compare[1], before);
        w.click("tab-settings", cx);
        assert!(core.read(cx).settings_open);
        w.click("check-updates", cx);
        assert!(!core.read(cx).settings.check_updates);
        for look in super::theme::THEMES {
            w.click(look, cx);
            assert_eq!(core.read(cx).settings.theme, look);
        }
    })
    .unwrap();
}

#[gpui_kit::test]
async fn a_point_is_dragged_removed_and_brought_back(cx: &mut TestAppContext) {
    let (window, core, _) = open("main", cx).await;
    cx.update_window(window, |_, w, cx| {
        let b = w.find("graph").bounds();
        let view = core.read(cx).graph.view(
            (b.left() + px(44.)) / px(1.),
            (b.top() + px(34.)) / px(1.),
            (b.size.width - px(44.)) / px(1.),
            (b.size.height - px(60.)) / px(1.),
        );
        let first = core.read(cx).profile().bands[0].clone();
        let n = core.read(cx).profile().bands.len();
        let (x, y) = view.node(&first);
        let at = point(px(x), px(y));
        w.drag(at, at + point(px(60.), px(40.)), cx);
        let moved = core.read(cx).profile().bands[0].clone();
        assert!(moved.freq > first.freq * 1.2 && moved.gain_db < first.gain_db - 1.0, "{moved:?}");
        core.update(cx, |m, _| m.commit());

        w.press("up", cx);
        assert!((core.read(cx).profile().bands[0].gain_db - moved.gain_db - 0.5).abs() < 1e-3);
        core.update(cx, |m, _| m.commit());
        w.press("delete", cx);
        assert_eq!(core.read(cx).profile().bands.len(), n - 1);
        for _ in 0..3 {
            w.press("ctrl-z", cx);
        }
        assert_eq!(core.read(cx).profile().bands[0], first);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn points_can_be_added_until_the_last_one(cx: &mut TestAppContext) {
    use simpleeq_core::MAX_BANDS;
    let (window, core, _) = open("main", cx).await;
    let bands = |cx: &mut TestAppContext| cx.read(|cx| core.read(cx).profile().bands.clone());
    for n in bands(cx).len()..MAX_BANDS {
        step(window, cx, |w, cx| w.click("add-point", cx));
        assert_eq!(bands(cx).len(), n + 1);
    }
    let mut places: Vec<u32> = bands(cx).iter().map(|b| b.freq as u32).collect();
    places.sort_unstable();
    places.dedup();
    assert_eq!(places.len(), MAX_BANDS, "none lies on another");
}

#[gpui_kit::test]
async fn the_big_gain_dial_works(cx: &mut TestAppContext) {
    let (window, core, _) = open("main", cx).await;
    cx.update_window(window, |_, w, cx| {
        let at = w.find("gain").bounds().center();
        w.drag(at, at - point(px(0.), px(40.)), cx);
        assert!(core.read(cx).profile().preamp_db > 5.0, "gain {}", core.read(cx).profile().preamp_db);
        w.pointer_down(at, MouseButton::Left, cx);
        w.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn a_number_can_be_typed(cx: &mut TestAppContext) {
    let (window, core, _) = open("main", cx).await;
    step(window, cx, |w, cx| w.click("gain-number", cx));
    step(window, cx, |w, cx| w.input("-4,5", cx));
    step(window, cx, |w, cx| w.press("enter", cx));
    assert_eq!(cx.read(|cx| core.read(cx).profile().preamp_db), -4.5);
    // Escape leaves everything as it was.
    step(window, cx, |w, cx| w.click("gain-number", cx));
    step(window, cx, |w, cx| w.input("7", cx));
    step(window, cx, |w, cx| w.press("escape", cx));
    assert_eq!(cx.read(|cx| core.read(cx).profile().preamp_db), -4.5);
}

#[gpui_kit::test]
async fn escape_leads_back(cx: &mut TestAppContext) {
    let (window, core, _) = open("main", cx).await;
    cx.update_window(window, |_, w, cx| {
        w.click("add-plugin", cx);
        assert!(core.read(cx).side == Side::Picker);
        w.press("escape", cx);
        assert!(core.read(cx).side == Side::Main);
        core.update(cx, |m, cx| {
            m.news_open = true;
            cx.notify();
        });
        w.render_frame(cx);
        w.press("escape", cx);
        assert!(!core.read(cx).news_open);
        assert!(!w.has_active_dialog(cx));
    })
    .unwrap();
}

#[gpui_kit::test]
async fn headphones_are_found_and_chosen(cx: &mut TestAppContext) {
    let (window, core, _) = open("headphones", cx).await;
    let before = cx.read(|cx| core.read(cx).settings.output.profiles.len());
    step(window, cx, |w, cx| w.click("search", cx));
    step(window, cx, |w, cx| w.input("EarPods", cx));
    assert_eq!(cx.read(|cx| core.read(cx).search.clone()), "EarPods");
    step(window, cx, |w, cx| {
        let first = w.find("search").bounds().center() + point(px(0.), px(58.));
        w.pointer_down(first, MouseButton::Left, cx);
        w.pointer_up(first, MouseButton::Left, cx);
    });
    cx.read(|cx| {
        let m = core.read(cx);
        assert_eq!(m.settings.output.profiles.len(), before + 1);
        assert!(m.profile().name.contains("EarPods") && m.side == Side::Headphones, "one can try the next");
    });
}

#[gpui_kit::test]
async fn escape_works_while_one_types(cx: &mut TestAppContext) {
    let (window, core, _) = open("picker", cx).await;
    step(window, cx, |w, cx| w.click("search", cx));
    step(window, cx, |w, cx| w.input("abc", cx));
    step(window, cx, |w, cx| w.press("escape", cx));
    assert!(cx.read(|cx| core.read(cx).side) == Side::Main);
}

#[gpui_kit::test]
async fn the_volume_of_listening_can_be_set(cx: &mut TestAppContext) {
    let (window, core, _) = open("hear", cx).await;
    let now = |cx: &mut TestAppContext| cx.read(|cx| core.read(cx).hear_db());
    assert_eq!(now(cx), 0.0, "as loud as the microphone");
    for (part, want) in [(0.95, 15.0..25.0), (0.2, -20.0..-8.0), (0.5, -0.1..0.1)] {
        step(window, cx, |w, cx| {
            let b = w.find("hear-volume-place").bounds();
            let at = point(b.left() + b.size.width * part, b.center().y);
            w.pointer_down(at, MouseButton::Left, cx);
            w.pointer_up(at, MouseButton::Left, cx);
        });
        assert!(want.contains(&now(cx)), "{} at {part}", now(cx));
    }
}

/// Hundreds of random actions all over the window. Nothing may crash or leave settings that make
/// no sense.
async fn monkey(view: &'static str, seed: u32, cx: &mut TestAppContext) {
    let (window, core, _) = open(view, cx).await;
    let mut n = seed;
    let mut next = move |limit: u32| {
        n ^= n << 13;
        n ^= n >> 17;
        n ^= n << 5;
        n % limit
    };
    const KEYS: [&str; 14] = [
        "tab",
        "enter",
        "escape",
        "space",
        "delete",
        "backspace",
        "up",
        "down",
        "left",
        "right",
        "ctrl-z",
        "ctrl-y",
        "shift-up",
        "home",
    ];
    for round in 0..350 {
        let mut at = || point(px(next(1050) as f32), px(next(740) as f32));
        let (a, b) = (at(), at());
        cx.update_window(window, |_, w, cx| {
            match next(10) {
                0..=4 => {
                    w.pointer_down(a, MouseButton::Left, cx);
                    w.pointer_up(a, MouseButton::Left, cx);
                }
                5 | 6 => w.drag(a, b, cx),
                7 => {
                    w.pointer_down(a, MouseButton::Right, cx);
                    w.pointer_up(a, MouseButton::Right, cx);
                }
                8 => w.press(KEYS[next(KEYS.len() as u32) as usize], cx),
                _ => w.input(["5", "-", "1,5к", "q", "я"][next(5) as usize], cx),
            };
            w.render_frame(cx);
        })
        .unwrap();
        core.update(cx, |m, _| {
            m.quitting = false;
            if round % 10 == 0 {
                m.tick(true, true, false);
            }
            for kind in Kind::ALL {
                let t = &m.settings[kind];
                assert!(t.active < t.profiles.len());
                assert!(t.profile().preamp_db.abs() <= GAIN_RANGE_DB);
                for b in &t.profile().bands {
                    assert!((20.0..=20_000.0).contains(&b.freq) && b.gain_db.abs() <= GAIN_RANGE_DB, "{b:?}");
                    assert!((MIN_Q..=MAX_Q).contains(&b.q), "{b:?}");
                }
            }
        });
    }
}

/// Other random lives than the ones below; `SIMPLEEQ_STRESS` is where they begin.
#[gpui_kit::test]
#[ignore = "a stress run, in release"]
async fn many_monkeys(cx: &mut TestAppContext) {
    let first: u32 = std::env::var("SIMPLEEQ_STRESS").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let start = std::time::Instant::now();
    let mut lives = 0;
    while start.elapsed().as_secs() < 25 {
        let view = ["main", "mic", "ten", "empty", "settings", "headphones", "picker", "hear"][lives as usize % 8];
        println!("life {lives} in {view}");
        monkey(view, first.wrapping_mul(7_919).wrapping_add(lives * 104_729) | 1, cx).await;
        lives += 1;
    }
    println!("STRESS {lives} lives of 350 actions");
}

#[gpui_kit::test]
async fn monkey_on_the_output(cx: &mut TestAppContext) {
    monkey("main", 1, cx).await;
}

#[gpui_kit::test]
async fn monkey_on_the_input(cx: &mut TestAppContext) {
    monkey("mic", 22, cx).await;
}

#[gpui_kit::test]
async fn monkey_with_ten_points(cx: &mut TestAppContext) {
    monkey("ten", 333, cx).await;
}

#[gpui_kit::test]
async fn monkey_with_nothing_set_up(cx: &mut TestAppContext) {
    monkey("empty", 666_666, cx).await;
}
