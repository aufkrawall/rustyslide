#![windows_subsystem = "windows"]

mod display;
mod icon;
mod ui;
mod win;

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use rune::login_item::{self, LoginItemOptions};
use rune::{App, AppHandle, CpuFirst, Tray, TrayEvent, TrayItem, TraySpec, WindowOptions};

pub enum Command {
    /// Re-scan monitors and report the current level to the popup.
    Refresh,
    /// A slow scan for built-in panels has finished.
    PanelsReady,
    Set(u8),
}

static WORKER: OnceLock<Sender<Command>> = OnceLock::new();
static APP: OnceLock<AppHandle<ui::State>> = OnceLock::new();
static TRAY: Mutex<Option<Tray>> = Mutex::new(None);
/// When the popup last closed itself because it lost focus.
static DISMISSED: Mutex<Option<Instant>> = Mutex::new(None);

pub fn send(command: Command) {
    if let Some(worker) = WORKER.get() {
        let _ = worker.send(command);
    }
}

pub fn hide_popup() {
    if let Some(app) = APP.get() {
        app.hide();
    }
}

pub fn turn_off_displays() {
    hide_popup();
    win::turn_off_displays();
}

fn main() {
    if !win::claim_single_instance() {
        return;
    }
    win::set_dpi_aware();
    win::follow_theme_in_menus();

    let app = App::new(ui::spec())
        .windowless()
        .keep_running()
        .cpu_first(CpuFirst::Only)
        .window_options(
            WindowOptions::default()
                .borderless(true)
                .resizable(false)
                .always_on_top(true)
                .min_size((ui::WIDTH, ui::HEIGHT))
                .windows(|w| w.tool_window(true).undecorated_shadow(true)),
        )
        .on_window(|window| {
            let _ = window.with_raw_handle(win::style_popup);
        })
        .on_window_focus(|event| {
            if !event.focused() {
                if let Ok(mut at) = DISMISSED.lock() {
                    *at = Some(Instant::now());
                }
                hide_popup();
            }
        });

    let _ = APP.set(app.handle());
    let (sender, receiver) = channel();
    let _ = WORKER.set(sender);
    std::thread::spawn(move || brightness_worker(receiver));
    // So the first popup opens with the real level.
    send(Command::Refresh);

    let spec = TraySpec::new(
        "rustyslide",
        "Rustyslide",
        tray_icon(win::taskbar_is_dark()),
    )
    .tooltip("Brightness")
    .menu(tray_menu());
    match Tray::new(spec, on_tray) {
        Ok(tray) => *TRAY.lock().unwrap_or_else(|e| e.into_inner()) = Some(tray),
        // Without the icon there is no way to reach the app.
        Err(_) => return,
    }

    app.run();
    drop(TRAY.lock().unwrap_or_else(|e| e.into_inner()).take());
}

fn tray_icon(taskbar_dark: bool) -> rune::TrayIcon {
    icon::sun(win::tray_icon_size(), taskbar_dark)
}

fn autostart() -> LoginItemOptions {
    LoginItemOptions::new()
        .app_id("rustyslide")
        .display_name("Rustyslide")
}

fn tray_menu() -> Vec<TrayItem> {
    let enabled = login_item::status_with(&autostart()).is_enabled();
    vec![
        TrayItem::check("autostart", "Start with Windows", enabled),
        TrayItem::Separator,
        TrayItem::action("quit", "Exit"),
    ]
}

fn with_tray(f: impl FnOnce(&Tray)) {
    if let Some(tray) = TRAY.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        f(tray);
    }
}

/// Runs on the tray's own thread.
fn on_tray(event: TrayEvent) {
    let Some(app) = APP.get() else { return };
    match event {
        TrayEvent::Activate { .. } => {
            // Pressing the icon takes focus first, which already closed an open popup.
            let just_dismissed = DISMISSED
                .lock()
                .is_ok_and(|at| at.is_some_and(|t| t.elapsed() < Duration::from_millis(300)));
            if app.is_visible() {
                app.hide();
            } else if !just_dismissed {
                app.update(|state, _| state.reopen());
                send(Command::Refresh);
                app.set_position(win::popup_position((ui::WIDTH, ui::HEIGHT)));
                app.open();
            }
        }
        TrayEvent::MenuOpened => {
            app.hide();
            win::follow_theme_in_menus();
            // The setting can be changed from Task Manager too.
            with_tray(|tray| tray.set_menu(tray_menu()));
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "autostart" => {
                let enabled = login_item::status_with(&autostart()).is_enabled();
                let _ = login_item::set_enabled_with(!enabled, &autostart());
                with_tray(|tray| tray.set_menu(tray_menu()));
            }
            "quit" => app.quit(),
            _ => {}
        },
        TrayEvent::ThemeChanged(dark) => with_tray(|tray| {
            let _ = tray.set_icon(tray_icon(dark));
        }),
        _ => {}
    }
}

/// How long built-in panels may hold up the other monitors. WMI normally answers well within this;
/// panels that take longer join through `Command::PanelsReady`.
const PANEL_WAIT: Duration = Duration::from_millis(300);

#[derive(Debug, PartialEq, Eq)]
struct Batch {
    refresh: bool,
    level: Option<u8>,
}

/// Collapses a batch of queued worker commands into a single refresh/set step.
fn collapse_batch(commands: impl IntoIterator<Item = Command>, chosen: &mut Option<u8>) -> Batch {
    let (mut refresh, mut late, mut level) = (false, false, None);
    for command in commands {
        match command {
            Command::Refresh => (refresh, *chosen) = (true, None),
            Command::PanelsReady => (refresh, late) = (true, true),
            Command::Set(value) => (level, *chosen) = (Some(value), Some(value)),
        }
    }
    if late {
        level = level.or(*chosen);
    }
    Batch { refresh, level }
}

/// Owns the monitor handles. DDC/CI writes take tens of milliseconds, so everything queued while
/// one is in flight collapses into the newest value and the UI never waits.
fn brightness_worker(commands: Receiver<Command>) {
    let mut monitors = Vec::new();
    // The level chosen since the popup opened, for panels that turn up after it was set.
    let mut chosen = None;
    while let Ok(first) = commands.recv() {
        let batch = collapse_batch(
            std::iter::once(first).chain(commands.try_iter()),
            &mut chosen,
        );
        let enumerated = batch.refresh || monitors.is_empty();
        if enumerated {
            monitors.clear();
            monitors = display::enumerate(PANEL_WAIT, || send(Command::PanelsReady));
        }
        if let Some(level) = batch.level {
            for monitor in &mut monitors {
                monitor.set(level);
            }
        }
        if enumerated {
            report(&monitors);
        }
    }
}

fn report(monitors: &[display::Monitor]) {
    let Some(app) = APP.get() else { return };
    let current = monitors.first().map(|m| m.level);
    let mode = match (
        monitors.iter().any(display::Monitor::is_hdr),
        monitors.iter().any(|m| !m.is_hdr()),
    ) {
        (true, true) => ui::Mode::Mixed,
        (true, false) => ui::Mode::Hdr,
        (false, true) => ui::Mode::Sdr,
        (false, false) => ui::Mode::None,
    };
    app.update(move |state, _| state.report(current, mode));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_followed_by_refresh_keeps_level_and_clears_chosen() {
        let mut chosen = None;
        let batch = collapse_batch([Command::Set(40), Command::Refresh], &mut chosen);
        assert_eq!(
            batch,
            Batch {
                refresh: true,
                level: Some(40),
            }
        );
        assert_eq!(chosen, None);
    }

    #[test]
    fn panels_ready_reapplies_chosen_level() {
        let mut chosen = Some(65);
        let batch = collapse_batch([Command::PanelsReady], &mut chosen);
        assert_eq!(
            batch,
            Batch {
                refresh: true,
                level: Some(65),
            }
        );
        assert_eq!(chosen, Some(65));
    }
}
