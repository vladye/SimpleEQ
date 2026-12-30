//! The window of SimpleEQ, made with GPUI and its component kit.

mod design;
mod desk;
mod options;
mod parts;
mod plot;
mod theme;

use crate::i18n;
use crate::shell::{FineClock, Shell};
use crate::state::SimpleEq;
use crate::tray::Action;
use design::{Live, Newer};
use desk::Desk;
use gpui_kit::component::TitleBar;
use gpui_kit::*;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use theme::pal;

/// SimpleEQ itself. Every part of the window reads it and calls it.
pub type Core = Entity<SimpleEq>;

pub struct Start {
    pub demo: bool,
    /// State to show, for checking the design.
    pub view: String,
    pub size: (f32, f32),
    pub hidden: bool,
    /// Page and place of the window of the program this one follows.
    pub at: Vec<String>,
    /// It has just taken the place of an older version.
    pub updated: bool,
}

fn window_options(size: (f32, f32)) -> WindowOptions {
    let mut options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            gpui_kit::size(px(size.0), px(size.1)),
        ))),
        window_min_size: Some(gpui_kit::size(px(1020.), px(660.))),
        // Shown by ourselves, when the first picture can be there.
        show: false,
        focus: false,
        // People watch SimpleEQ beside other programs, so it does not slow down there.
        inactive_frame_interval: None,
        ..TitleBar::window_options()
    };
    if let Some(bar) = &mut options.titlebar {
        bar.title = Some(crate::TITLE.into());
    }
    options
}

/// What has to happen once before the window can be made.
fn prepare(core: &Core, cx: &mut App) {
    gpui_kit::init(cx);
    set_kit_language();
    theme::apply(&core.read(cx).settings.theme.clone(), cx);
    desk::bind_keys(cx);
}

fn set_kit_language() {
    gpui_kit::component::set_locale(match i18n::language() {
        i18n::Language::Ukrainian => "uk",
        i18n::Language::English => "en",
        i18n::Language::Russian => "ru",
    });
}

pub fn run(start: Start) {
    let app = gpui_kit::application().with_assets(parts::Assets).with_quit_mode(QuitMode::Explicit);
    app.run(move |cx| {
        let core = cx.new(|_| {
            let mut m = SimpleEq::new(start.demo, &start.view);
            if start.updated {
                m.welcome();
            }
            m
        });
        prepare(&core, cx);
        let inside = core.clone();
        let opened = gpui_kit::open_window(window_options(start.size), cx, move |window, cx| {
            window.on_window_should_close(cx, |_, _| {
                Shell::ask_to_hide(); // the main loop does it, where nothing is borrowed
                false
            });
            cx.new(|cx| Desk::new(inside, window, cx))
        });
        cx.spawn(async move |cx| {
            let (window, desk) = match opened.await {
                Ok(opened) => opened,
                Err(e) => {
                    rfd::MessageDialog::new().set_title(crate::TITLE).set_description(e.to_string()).show();
                    cx.update(|cx| cx.quit());
                    return;
                }
            };
            main_loop(start, core, window, desk, cx).await;
        })
        .detach();
    });
}

fn hwnd_of(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0, // only in tests
    }
}

/// Runs on the main thread. Between two updates nothing of GPUI is borrowed, so this is the place
/// for everything that may send window messages: plugins, showing and hiding, the tray.
async fn main_loop(start: Start, core: Core, window: AnyWindowHandle, desk: Entity<Desk>, cx: &mut AsyncApp) {
    let hwnd = window.update(cx, |_, window, _| hwnd_of(window)).unwrap_or(0);
    let use_tray = !start.demo || start.hidden || start.view == "tray";
    let mut shell = Shell::new(hwnd, use_tray, start.hidden);
    let place: Vec<i32> = start.at.iter().skip(1).filter_map(|v| v.parse().ok()).collect();
    match (start.at.first(), <[i32; 4]>::try_from(place)) {
        (Some(page), Ok(place)) => {
            shell.place_at(place);
            cx.update_entity(&core, |m, _| m.show_page(page));
        }
        _ => shell.place(start.size.0, start.size.1),
    }
    if start.demo && std::env::var_os("SIMPLEEQ_DEMO_AWAY").is_some() {
        shell.go_away();
    }
    let paint_frame = |shell: &Shell, cx: &AsyncApp| {
        let p = cx.update(|cx| pal(cx));
        shell.color_frame(theme::bytes(p.frame), theme::bytes(p.line), theme::bytes(p.ink), p.light);
    };
    paint_frame(&shell, cx);
    let (mut theme, mut language) = cx.read_entity(&core, |m, _| (m.settings.theme.clone(), i18n::language()));
    if !start.hidden {
        shell.show(!start.demo && start.at.is_empty());
    }

    let (plot, frames) = cx.read_entity(&desk, |d, cx| (d.plot.clone(), d.plot.read(cx).frames.clone()));
    let mut trace = std::env::var_os("SIMPLEEQ_TRACE").map(|p| (PathBuf::from(p), Instant::now(), frames.get()));
    let mut clock = None;
    let mut next = Instant::now();
    let mut told = Instant::now();
    let mut live = Live::start();
    loop {
        // Plugins first: their windows live from these calls.
        let mut work = cx.update_entity(&core, |m, _| m.plugins_out());
        work.run();
        cx.update_entity(&core, |m, _| m.plugins_back(work));

        shell.obey();
        let (input, output) = cx.read_entity(&core, |m, _| (m.settings.input.enabled, m.settings.output.enabled));
        let wish = shell.serve_tray(input, output);
        let visible = shell.is_open();
        let seen = visible && !shell.is_covered();
        let busy = Shell::button_is_down();
        let (pause, quitting) = cx.update_entity(&core, |m, cx| {
            match wish {
                Some(Action::ToggleMicrophone) => m.settings.input.enabled ^= true,
                Some(Action::ToggleSound) => m.settings.output.enabled ^= true,
                Some(Action::Quit) => m.quitting = true,
                _ => {}
            }
            let pause = m.tick(visible, seen, busy);
            // Small texts such as the delay need no more than this. The sound has its own pace.
            if wish.is_some() || told.elapsed() > Duration::from_millis(200) {
                told = Instant::now();
                if seen {
                    cx.notify();
                }
            }
            (pause, m.quitting)
        });
        if wish == Some(Action::Open) {
            shell.show(true);
        }
        if quitting || shell.asked_to_quit() {
            break;
        }
        match live.as_mut().and_then(Live::look) {
            Some(Newer::Design) => {
                cx.update(|cx| theme::apply(&theme, cx));
                paint_frame(&shell, cx);
            }
            Some(Newer::Wrong(e)) => cx.update_entity(&core, |m, _| m.say(e, true)),
            Some(Newer::Program) => {
                let mut more = if visible { Vec::new() } else { vec!["--tray".to_owned()] };
                more.extend([crate::update::AT.to_owned(), cx.read_entity(&core, |m, _| m.page()).to_owned()]);
                more.extend(shell.place_now().map(|v| v.to_string()));
                crate::update::restart_at_the_end(more);
                break;
            }
            None => {}
        }

        let now = cx.read_entity(&core, |m, _| (m.settings.theme.clone(), i18n::language()));
        if now.0 != theme {
            theme = now.0;
            cx.update(|cx| theme::apply(&theme, cx));
            paint_frame(&shell, cx);
        }
        if now.1 != language {
            language = now.1;
            set_kit_language();
            cx.update_entity(&core, |_, cx| cx.notify());
        }
        if seen {
            cx.update_entity(&desk, |d, cx| d.move_on(cx));
        }
        if let Some((file, since, before)) = &mut trace
            && since.elapsed() > Duration::from_secs(1)
        {
            let rate = (frames.get() - *before) as f32 / since.elapsed().as_secs_f32();
            let _ = std::fs::write(file, format!("{rate:.1}"));
            (*since, *before) = (Instant::now(), frames.get());
        }

        // Without this, timers are only as exact as the clock of Windows: 15.6 ms.
        match (seen, clock.is_some()) {
            (true, false) => clock = Some(FineClock::start()),
            (false, true) => clock = None,
            _ => {}
        }
        // A steady beat: waiting after the work would drift. Never zero, or nothing else gets a turn.
        next = (next + pause).max(Instant::now() + Duration::from_millis(1));
        cx.background_executor().timer(next - Instant::now()).await;
    }
    drop(plot);
    shell.leave();
    let mut work = cx.update_entity(&core, |m, _| m.plugins_out());
    work.stop();
    cx.update_entity(&core, |m, _| {
        m.plugins_back(work);
        m.shut_down();
    });
    cx.update(|cx| cx.quit());
}

#[cfg(test)]
mod tests;
