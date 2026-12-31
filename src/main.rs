#![windows_subsystem = "windows"]

mod display;
mod icon;
mod ui;
mod win;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use rune::login_item::{self, LoginItemOptions, LoginItemStatus};
use rune::{App, AppHandle, CpuFirst, Tray, TrayEvent, TrayItem, TraySpec, WindowOptions};

pub enum Command {
    /// Re-scan monitors and report the current level to the popup.
    Refresh,
    /// A slow scan for built-in panels has finished.
    PanelsReady,
    DisplayChanged {
        force: bool,
    },
    Set {
        level: u8,
        revision: u64,
    },
    PanelWrite {
        instance: String,
        revision: u64,
        result: Result<u8, String>,
    },
}

static WORKER: OnceLock<Sender<Command>> = OnceLock::new();
static APP: OnceLock<AppHandle<ui::State>> = OnceLock::new();
static TRAY: Mutex<Option<Tray>> = Mutex::new(None);
static STARTUP_ERROR: AtomicBool = AtomicBool::new(false);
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

pub fn display_changed(force: bool) {
    if APP.get().is_some_and(|app| app.is_visible()) {
        send(Command::DisplayChanged { force });
    }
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
    drop_outside_lock(&TRAY);
}

fn drop_outside_lock<T>(slot: &Mutex<Option<T>>) {
    let value = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(value);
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
    let status = login_item::status_with(&autostart());
    tray_menu_for(status, STARTUP_ERROR.load(Ordering::Relaxed))
}

fn tray_menu_for(status: LoginItemStatus, failed: bool) -> Vec<TrayItem> {
    let mut items = vec![autostart_item(status)];
    if failed {
        items.push(
            TrayItem::action("startup_error", "Could not change startup setting").enabled(false),
        );
    }
    items.extend([TrayItem::Separator, TrayItem::action("quit", "Exit")]);
    items
}

fn autostart_item(status: LoginItemStatus) -> TrayItem {
    match status {
        LoginItemStatus::RequiresApproval => TrayItem::action(
            "autostart_settings",
            "Start with Windows: enable in Startup apps…",
        ),
        LoginItemStatus::Unsupported | LoginItemStatus::NotFound => {
            TrayItem::check("autostart", "Start with Windows (unavailable)", false).enabled(false)
        }
        _ => TrayItem::check("autostart", "Start with Windows", status.is_enabled()),
    }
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
                let status = login_item::status_with(&autostart());
                let failed = if status == LoginItemStatus::RequiresApproval {
                    !win::open_startup_settings()
                } else {
                    login_item::set_enabled_with(!status.is_enabled(), &autostart()).is_err()
                };
                STARTUP_ERROR.store(failed, Ordering::Relaxed);
                if failed {
                    win::diagnostic("could not change startup setting");
                }
                with_tray(|tray| tray.set_menu(tray_menu()));
            }
            "autostart_settings" => {
                let failed = !win::open_startup_settings();
                STARTUP_ERROR.store(failed, Ordering::Relaxed);
                if failed {
                    win::diagnostic("could not open Startup apps settings");
                }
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
    check_topology: bool,
    level: Option<(u8, u64)>,
    completed: Vec<(String, u64, Result<u8, String>)>,
}

/// Coalesce adjacent slider updates without moving a write across a topology refresh.
fn next_batch(commands: &mut VecDeque<Command>) -> Option<Batch> {
    let mut batch = Batch {
        refresh: false,
        check_topology: false,
        level: None,
        completed: Vec::new(),
    };
    match commands.pop_front()? {
        Command::Refresh | Command::PanelsReady => batch.refresh = true,
        Command::DisplayChanged { force } => {
            batch.check_topology = true;
            batch.refresh = force;
        }
        Command::Set { level, revision } => {
            batch.level = Some((level, revision));
            while matches!(commands.front(), Some(Command::Set { .. })) {
                if let Some(Command::Set { level, revision }) = commands.pop_front() {
                    batch.level = Some((level, revision));
                }
            }
        }
        Command::PanelWrite {
            instance,
            revision,
            result,
        } => {
            batch.completed.push((instance, revision, result));
        }
    }
    Some(batch)
}

/// A pending scan may only receive changes made while its own panel was present.
#[derive(Default)]
struct DeferredPanels(HashMap<String, (u8, u64, bool)>);

/// What a finished scan yields: the writes for materialized panels and the revisions abandoned
/// without any display having taken them.
type ScanFinish = (Vec<(String, (u8, u64))>, Vec<u64>);

impl DeferredPanels {
    /// `answered` means a present display took the same revision, so its completion already
    /// reached the popup.
    fn remember(&mut self, pending: &[String], level: u8, revision: u64, answered: bool) {
        for instance in pending {
            self.0.insert(instance.clone(), (level, revision, answered));
        }
    }

    /// Returns the writes for panels that materialized and the revisions abandoned with no
    /// display having taken them, which the popup must be told about.
    fn finish(&mut self, instances: impl IntoIterator<Item = String>) -> ScanFinish {
        let mut writes = Vec::new();
        for instance in instances {
            if let Some((level, revision, _)) = self.0.remove(&instance) {
                writes.push((instance, (level, revision)));
            }
        }
        let kept: Vec<u64> = writes.iter().map(|(_, (_, revision))| *revision).collect();
        let candidates: Vec<(u64, bool)> = std::mem::take(&mut self.0)
            .into_iter()
            .map(|(_, (_, revision, answered))| (revision, answered))
            .collect();
        (writes, Self::abandoned(candidates, &kept))
    }

    /// Drops entries whose panel left the display topology while its scan is still pending,
    /// and returns the revisions to report as unanswered.
    fn prune(&mut self, live: &HashSet<String>) -> Vec<u64> {
        let kept: Vec<u64> = self
            .0
            .iter()
            .filter(|(instance, _)| live.contains(*instance))
            .map(|(_, (_, revision, _))| *revision)
            .collect();
        let orphaned: Vec<(u64, bool)> = self
            .0
            .iter()
            .filter(|(instance, _)| !live.contains(*instance))
            .map(|(_, (_, revision, answered))| (*revision, *answered))
            .collect();
        self.0.retain(|instance, _| live.contains(instance));
        Self::abandoned(orphaned, &kept)
    }

    /// Revisions among `candidates` that no kept entry answers: unanswered ones whose revision
    /// no kept entry shares.
    fn abandoned(candidates: Vec<(u64, bool)>, kept: &[u64]) -> Vec<u64> {
        let mut abandoned: Vec<u64> = candidates
            .into_iter()
            .filter(|(revision, answered)| !answered && !kept.contains(revision))
            .map(|(revision, _)| revision)
            .collect();
        abandoned.sort_unstable();
        abandoned.dedup();
        abandoned
    }
}

/// Keep repeated driver failures useful without logging every slider movement.
#[derive(Default)]
struct FailureLog(HashMap<String, u32>);

impl FailureLog {
    fn record(&mut self, error: &str) {
        if !self.0.contains_key(error) && self.0.len() >= 16 {
            return;
        }
        let count = self.0.entry(error.to_owned()).or_default();
        *count = count.saturating_add(1);
        if count.is_power_of_two() {
            win::diagnostic(&format!("{error} (occurrence {count})"));
        }
    }
}

/// A superseded WMI completion may still have changed the hardware. Keep that confirmed
/// level for a later failure, while only reporting the newest request to the popup.
#[derive(Default)]
struct PanelWrites {
    requested: HashMap<String, u64>,
    confirmed: HashMap<String, u64>,
}

impl PanelWrites {
    fn begin(&mut self, instance: &str, revision: u64) {
        self.requested.insert(instance.to_owned(), revision);
    }

    fn complete(&mut self, instance: &str, revision: u64, succeeded: bool) -> (bool, bool) {
        let latest = self.requested.get(instance) == Some(&revision);
        if latest {
            self.requested.remove(instance);
        }
        let update = succeeded
            && self
                .confirmed
                .get(instance)
                .is_none_or(|&known| revision >= known);
        if update {
            self.confirmed.insert(instance.to_owned(), revision);
        }
        (latest, update)
    }
}

/// Owns the monitor handles. DDC/CI writes take tens of milliseconds, so everything queued while
/// one is in flight collapses into the newest value and the UI never waits.
fn brightness_worker(commands: Receiver<Command>) {
    let mut monitors = Vec::new();
    let mut pending_panels = Vec::new();
    let mut deferred = DeferredPanels::default();
    let mut panel_writes = PanelWrites::default();
    let mut topology = Vec::new();
    let mut unavailable = false;
    let mut last_revision = 0;
    let mut failures = FailureLog::default();
    while let Ok(first) = commands.recv() {
        let mut queued: VecDeque<_> = std::iter::once(first).chain(commands.try_iter()).collect();
        while let Some(batch) = next_batch(&mut queued) {
            for (instance, revision, result) in batch.completed {
                let (latest, update_cache) =
                    panel_writes.complete(&instance, revision, result.is_ok());
                if let Err(error) = &result {
                    failures.record(error);
                }
                if let Some(index) = monitors
                    .iter()
                    .position(|m: &display::Monitor| m.panel_instance() == Some(&instance))
                {
                    let monitor = &mut monitors[index];
                    match result {
                        Ok(level) => {
                            if update_cache {
                                monitor.level = level;
                            }
                            if latest {
                                notify_write(
                                    revision,
                                    (index == 0).then_some(monitor.level),
                                    false,
                                );
                            }
                        }
                        Err(_) => {
                            if latest {
                                notify_write(revision, (index == 0).then_some(monitor.level), true);
                            }
                        }
                    }
                } else if latest {
                    // The panel left the monitor list while its write was in flight; report the
                    // level of a display that is present so the popup re-syncs instead of
                    // keeping the gone panel's requested level.
                    let (level, failed) = gone_panel_notice(&monitors, &result);
                    notify_write(revision, level, failed);
                }
            }
            // A display can change before its window notification reaches us. Never write using
            // handles from a different topology or HDR mode.
            let changed =
                (batch.level.is_some() || batch.check_topology) && display::topology() != topology;
            if batch.check_topology
                && (changed || batch.refresh)
                && let Some(app) = APP.get()
            {
                app.update(move |state, _| state.topology_changed(last_revision));
            }
            let enumerated = batch.refresh || monitors.is_empty() || changed;
            if enumerated {
                monitors.clear();
                let found = display::enumerate(PANEL_WAIT, || send(Command::PanelsReady));
                monitors = found.monitors;
                pending_panels = found.pending_panels;
                topology = found.topology;
                unavailable = found.unavailable;
                if !found.panels_pending {
                    let ready = monitors
                        .iter()
                        .filter_map(|m| m.panel_instance().map(str::to_owned));
                    let (writes, abandoned) = deferred.finish(ready);
                    if batch.level.is_none() {
                        for (instance, (level, revision)) in writes {
                            if let Some(index) = monitors
                                .iter()
                                .position(|m| m.panel_instance() == Some(&instance))
                            {
                                apply_write(
                                    &mut monitors[index],
                                    level,
                                    revision,
                                    index == 0,
                                    &mut panel_writes,
                                    &mut failures,
                                );
                            }
                        }
                    }
                    for revision in abandoned {
                        // The panel never materialized and no other display took the request.
                        notify_unanswered(revision);
                    }
                }
                // A deferred panel that left the display topology can never materialize while
                // its scan is still pending; report it instead of waiting forever.
                let live: HashSet<String> = pending_panels
                    .iter()
                    .cloned()
                    .chain(
                        monitors
                            .iter()
                            .filter_map(|m| m.panel_instance().map(str::to_owned)),
                    )
                    .collect();
                for revision in deferred.prune(&live) {
                    notify_unanswered(revision);
                }
            }
            if let Some((level, revision)) = batch.level {
                last_revision = revision;
                if let Some(revision) = apply_request(
                    &mut monitors,
                    &pending_panels,
                    &mut deferred,
                    level,
                    revision,
                    &mut panel_writes,
                    &mut failures,
                ) {
                    // No display can take the request; report it or the popup waits for a
                    // completion that never comes.
                    notify_unanswered(revision);
                }
            }
            if enumerated {
                report(&monitors, unavailable);
            }
        }
    }
}

/// The notice for a completed write whose panel is no longer present: the level of a display
/// that is actually there (none when all displays are gone), and whether the write failed.
fn gone_panel_notice(
    monitors: &[display::Monitor],
    result: &Result<u8, String>,
) -> (Option<u8>, bool) {
    (monitors.first().map(|m| m.level), result.is_err())
}

/// Applies a request to every present monitor and remembers it for pending panels. Returns the
/// revision to report as unanswered when no display can take it, so the popup does not wait for
/// a completion that never comes.
fn apply_request(
    monitors: &mut [display::Monitor],
    pending: &[String],
    deferred: &mut DeferredPanels,
    level: u8,
    revision: u64,
    panel_writes: &mut PanelWrites,
    failures: &mut FailureLog,
) -> Option<u64> {
    deferred.remember(pending, level, revision, !monitors.is_empty());
    for (index, monitor) in monitors.iter_mut().enumerate() {
        apply_write(monitor, level, revision, index == 0, panel_writes, failures);
    }
    (monitors.is_empty() && pending.is_empty()).then_some(revision)
}

fn apply_write(
    monitor: &mut display::Monitor,
    level: u8,
    revision: u64,
    first: bool,
    panel_writes: &mut PanelWrites,
    failures: &mut FailureLog,
) {
    let instance = monitor.panel_instance().map(str::to_owned);
    if let Some(instance) = &instance {
        panel_writes.begin(instance, revision);
    }
    let callback_instance = instance.clone();
    let complete = Box::new(move |result| {
        if let Some(instance) = callback_instance {
            send(Command::PanelWrite {
                instance,
                revision,
                result,
            });
        }
    });
    match monitor.set(level, complete) {
        Ok(Some(applied)) => notify_write(revision, first.then_some(applied), false),
        Ok(None) => {}
        Err(error) => {
            if let Some(instance) = instance {
                panel_writes.complete(&instance, revision, false);
            }
            failures.record(&error);
            notify_write(revision, first.then_some(monitor.level), true);
        }
    }
}

fn notify_write(revision: u64, level: Option<u8>, failed: bool) {
    if let Some(app) = APP.get() {
        app.update(move |state, _| state.write_result(revision, level, failed));
    }
}

/// Tell the popup that its newest request reached no display at all.
fn notify_unanswered(revision: u64) {
    if let Some(app) = APP.get() {
        app.update(move |state, _| state.request_unanswered(revision));
    }
}

fn report(monitors: &[display::Monitor], unavailable: bool) {
    let Some(app) = APP.get() else { return };
    let current = monitors.first().map(|m| m.level);
    let steps = monitors
        .first()
        .map(display::Monitor::steps)
        .unwrap_or_default();
    let mode = match (
        monitors.iter().any(display::Monitor::is_hdr),
        monitors.iter().any(|m| !m.is_hdr()),
    ) {
        (true, true) => ui::Mode::Mixed,
        (true, false) => ui::Mode::Hdr,
        (false, true) => ui::Mode::Sdr,
        (false, false) => ui::Mode::None,
    };
    app.update(move |state, _| {
        state.report(current, mode, steps);
        state.report_unavailable(unavailable);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_followed_by_refresh_keeps_order() {
        let mut queued = VecDeque::from([
            Command::Set {
                level: 40,
                revision: 1,
            },
            Command::Refresh,
        ]);
        let batch = next_batch(&mut queued).unwrap();
        assert_eq!(
            batch,
            Batch {
                refresh: false,
                check_topology: false,
                level: Some((40, 1)),
                completed: vec![],
            }
        );
        assert!(next_batch(&mut queued).unwrap().refresh);
    }

    #[test]
    fn delayed_panel_only_receives_its_own_pending_change() {
        let mut deferred = DeferredPanels::default();
        deferred.remember(&["laptop".into()], 65, 1, false);
        // A popup refresh must not discard the pending change, and an unrelated
        // newly connected monitor must not receive it.
        assert_eq!(
            next_batch(&mut VecDeque::from([Command::Refresh]))
                .unwrap()
                .level,
            None
        );
        let (writes, abandoned) = deferred.finish(["external".into(), "laptop".into()]);
        assert_eq!(writes, vec![("laptop".into(), (65, 1))]);
        assert!(abandoned.is_empty());
        assert!(deferred.finish(["laptop".into()]).1.is_empty());
    }

    #[test]
    fn a_request_no_display_can_take_is_reported_as_unanswered() {
        let mut deferred = DeferredPanels::default();
        let mut writes = PanelWrites::default();
        let mut failures = FailureLog::default();
        // No monitor and no pending panel: the request goes nowhere and must be reported.
        assert_eq!(
            apply_request(
                &mut [],
                &[],
                &mut deferred,
                100,
                7,
                &mut writes,
                &mut failures
            ),
            Some(7)
        );
        // A pending panel can still take it later, so the popup keeps waiting for the
        // completion and the request stays remembered for that panel only.
        assert_eq!(
            apply_request(
                &mut [],
                &["panel".into()],
                &mut deferred,
                100,
                8,
                &mut writes,
                &mut failures
            ),
            None
        );
        let (writes, abandoned) = deferred.finish(["panel".into()]);
        assert_eq!(writes, vec![("panel".into(), (100, 8))]);
        assert!(abandoned.is_empty());
    }

    #[test]
    fn a_gone_panels_completion_reports_a_present_display() {
        assert_eq!(gone_panel_notice(&[], &Ok(100)), (None, false));
        assert_eq!(
            gone_panel_notice(&[display::fake_monitor(30)], &Ok(100)),
            (Some(30), false)
        );
        assert_eq!(
            gone_panel_notice(&[display::fake_monitor(30)], &Err("write failed".into())),
            (Some(30), true)
        );
    }

    #[test]
    fn consecutive_sets_collapse_without_crossing_refresh() {
        let mut commands = VecDeque::from([
            Command::Set {
                level: 20,
                revision: 1,
            },
            Command::Set {
                level: 30,
                revision: 2,
            },
            Command::PanelsReady,
            Command::Set {
                level: 40,
                revision: 3,
            },
        ]);
        assert_eq!(next_batch(&mut commands).unwrap().level, Some((30, 2)));
        assert!(next_batch(&mut commands).unwrap().refresh);
        assert_eq!(next_batch(&mut commands).unwrap().level, Some((40, 3)));
        assert!(next_batch(&mut commands).is_none());
    }

    #[test]
    fn newest_pending_level_wins_and_missing_panels_are_reported() {
        let mut deferred = DeferredPanels::default();
        deferred.remember(&["a".into(), "b".into()], 25, 1, false);
        deferred.remember(&["a".into()], 80, 2, false);
        let (writes, abandoned) = deferred.finish(["a".into()]);
        assert_eq!(writes, vec![("a".into(), (80, 2))]);
        // The panel that never materialized is reported, since no display took its revision.
        assert_eq!(abandoned, vec![1]);
        assert!(deferred.finish(["b".into()]).1.is_empty());
    }

    #[test]
    fn an_abandoned_deferred_request_is_only_reported_when_unanswered() {
        let mut deferred = DeferredPanels::default();
        // The request reached no present display and waits for a panel that never comes.
        deferred.remember(&["panel".into()], 100, 7, false);
        let (writes, abandoned) = deferred.finish(Vec::new());
        assert!(writes.is_empty());
        assert_eq!(abandoned, vec![7]);
        // A request another display already took is not reported again.
        deferred.remember(&["panel".into()], 100, 8, true);
        let (_, abandoned) = deferred.finish(Vec::new());
        assert!(abandoned.is_empty());
        // A revision another deferred panel materialized for is answered by that write.
        deferred.remember(&["a".into(), "b".into()], 60, 9, false);
        let (writes, abandoned) = deferred.finish(["a".into()]);
        assert_eq!(writes, vec![("a".into(), (60, 9))]);
        assert!(abandoned.is_empty());
    }

    #[test]
    fn a_deferred_panel_that_left_the_topology_is_reported_while_the_scan_is_blocked() {
        let mut deferred = DeferredPanels::default();
        let live: HashSet<String> = ["panel".into()].into_iter().collect();
        // The panel is still connected and its scan pending: the request keeps waiting.
        deferred.remember(&["panel".into()], 100, 7, false);
        assert!(deferred.prune(&live).is_empty());
        // The panel leaves the topology while the scan stays blocked: the request is reported.
        assert_eq!(deferred.prune(&HashSet::new()), vec![7]);
        // A request another display already took is not reported again.
        deferred.remember(&["panel".into()], 100, 8, true);
        assert!(deferred.prune(&HashSet::new()).is_empty());
        // A revision a live sibling entry still answers is not reported.
        deferred.remember(&["a".into(), "b".into()], 60, 9, false);
        let live: HashSet<String> = ["a".into()].into_iter().collect();
        assert!(deferred.prune(&live).is_empty());
        assert_eq!(deferred.finish(["a".into()]).0, vec![("a".into(), (60, 9))]);
    }

    #[test]
    fn superseded_success_is_retained_if_the_newer_write_fails() {
        let mut writes = PanelWrites::default();
        let mut cached = 50;
        writes.begin("panel", 1);
        writes.begin("panel", 2);
        let (latest, update) = writes.complete("panel", 1, true);
        assert!(!latest);
        if update {
            cached = 60;
        }
        let (latest, update) = writes.complete("panel", 2, false);
        assert!(latest);
        assert!(!update);
        assert_eq!(cached, 60);
        // An older late completion cannot replace a newer confirmed level.
        writes.begin("panel", 3);
        assert_eq!(writes.complete("panel", 3, true), (true, true));
        assert_eq!(writes.complete("panel", 1, true), (false, false));
    }

    #[test]
    fn startup_approval_is_explained_and_opens_settings() {
        assert!(
            matches!(autostart_item(LoginItemStatus::RequiresApproval), TrayItem::Action { id, label, enabled: true } if id == "autostart_settings" && label.contains("Startup apps"))
        );
        assert!(matches!(
            autostart_item(LoginItemStatus::Enabled),
            TrayItem::Check { checked: true, .. }
        ));
        assert!(matches!(
            autostart_item(LoginItemStatus::Disabled),
            TrayItem::Check { checked: false, .. }
        ));
        assert!(tray_menu_for(LoginItemStatus::Disabled, true).iter().any(|item| matches!(item, TrayItem::Action { id, enabled: false, .. } if id == "startup_error")));
    }

    #[test]
    fn shutdown_drops_the_tray_after_unlocking() {
        use std::sync::{
            Arc, Weak,
            atomic::{AtomicBool, Ordering},
        };
        struct Probe {
            slot: Weak<Mutex<Option<Probe>>>,
            unlocked: Arc<AtomicBool>,
        }
        impl Drop for Probe {
            fn drop(&mut self) {
                self.unlocked.store(
                    self.slot.upgrade().unwrap().try_lock().is_ok(),
                    Ordering::SeqCst,
                );
            }
        }
        let slot = Arc::new(Mutex::new(None));
        let unlocked = Arc::new(AtomicBool::new(false));
        *slot.lock().unwrap() = Some(Probe {
            slot: Arc::downgrade(&slot),
            unlocked: unlocked.clone(),
        });
        drop_outside_lock(&slot);
        assert!(unlocked.load(Ordering::SeqCst));
    }
}
