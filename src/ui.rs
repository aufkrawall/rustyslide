//! The popup: a caption and one slider, in the style of a Windows 11 flyout.

use rune::tok::{self, type_};
use rune::{
    AppSpec, Cx, Drag, El, Icon, Key, KeyEvent, Phase, Tx, WheelEvent, col, el, icon, oklch, row,
    spacer, text,
};

pub const WIDTH: f32 = 320.0;
pub const HEIGHT: f32 = 84.0;

const PAD: f32 = 16.0;
const ICON: f32 = 18.0;
const VALUE: f32 = 28.0;
const GAP: f32 = 12.0;
const TRACK: f32 = WIDTH - 2.0 * PAD - ICON - VALUE - 2.0 * GAP;
const ROW: f32 = 28.0;
const THUMB: f32 = 20.0;
const DOT: f32 = 12.0;
const RAIL: f32 = 4.0;
const BUTTON: f32 = 24.0;
const POWER: f32 = 16.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Loading,
    Sdr,
    Hdr,
    Mixed,
    None,
}

pub struct State {
    level: u8,
    mode: Mode,
    /// Set once the user moves the slider, so a slow monitor read cannot pull it back.
    touched: bool,
    /// A requested write has not reported back yet, so reads must not pull its level back.
    awaiting: bool,
    /// The percentages the display supports; empty when every percent works.
    steps: Vec<u8>,
    /// The power button was clicked once and waits for the confirming click.
    armed: bool,
    wheel_remainder: f32,
    revision: u64,
    write_failed: bool,
    unavailable: bool,
}

impl State {
    /// A fixed state for `examples/shot.rs`.
    #[allow(dead_code)]
    pub fn demo(armed: bool) -> Self {
        State {
            level: 70,
            mode: Mode::Hdr,
            touched: false,
            awaiting: false,
            steps: Vec::new(),
            armed,
            wheel_remainder: 0.0,
            revision: 0,
            write_failed: false,
            unavailable: false,
        }
    }

    pub fn report(&mut self, level: Option<u8>, mode: Mode, steps: Vec<u8>) {
        self.mode = mode;
        self.steps = steps;
        if let (Some(level), false) = (level, self.touched) {
            self.level = level;
        }
    }

    pub fn report_unavailable(&mut self, unavailable: bool) {
        self.unavailable = unavailable;
    }

    /// A new popup session: the next monitor read wins again, unless a write is still in
    /// flight — its completion, not a read taken before it took effect, then sets the level.
    pub fn reopen(&mut self) {
        self.touched = self.awaiting;
        self.armed = false;
        self.wheel_remainder = 0.0;
        self.write_failed = false;
        self.unavailable = false;
        self.mode = Mode::Loading;
    }

    pub fn topology_changed(&mut self, revision: u64) {
        if self.revision == revision {
            self.touched = self.awaiting;
            self.mode = Mode::Loading;
            self.write_failed = false;
        }
    }

    pub fn write_result(&mut self, revision: u64, level: Option<u8>, failed: bool) {
        // A completion for the newest request applies even after a reopen cleared `touched`;
        // only superseded requests are ignored.
        if self.revision == revision {
            if let Some(level) = level {
                self.level = level;
            }
            self.write_failed |= failed;
            self.awaiting = false;
        }
    }

    /// The newest request reached no display: nothing is in flight for it, so reads win again
    /// immediately instead of waiting for a completion that never comes.
    pub fn request_unanswered(&mut self, revision: u64) {
        if self.revision == revision {
            self.awaiting = false;
            self.touched = false;
            self.write_failed = true;
        }
    }

    /// True on the confirming click; the first one only arms the button.
    fn press_power(&mut self) -> bool {
        self.armed = !self.armed;
        !self.armed
    }

    /// Returns `(shown_changed, command_to_send)`.
    fn apply_set(&mut self, level: i32) -> (bool, Option<u8>) {
        let level = level.clamp(0, 100) as u8;
        let first_touch = !self.touched;
        self.touched = true;
        self.armed = false;
        let changed = level != self.level;
        if changed || first_touch {
            self.level = level;
            (changed, Some(level))
        } else {
            (false, None)
        }
    }

    /// True when the shown value changed.
    fn set(&mut self, level: i32) -> bool {
        if self.mode == Mode::None {
            self.armed = false;
            return false;
        }
        let (changed, send) = self.apply_set(level);
        if let Some(level) = send {
            self.revision = self.revision.wrapping_add(1);
            self.awaiting = true;
            self.write_failed = false;
            crate::send(crate::Command::Set {
                level,
                revision: self.revision,
            });
        }
        changed
    }

    fn step(&mut self, by: i32) {
        self.armed = false;
        if by == 0 || self.mode == Mode::Loading || self.mode == Mode::None {
            return;
        }
        if self.steps.is_empty() {
            self.set(i32::from(self.level).saturating_add(by));
            return;
        }
        // A display with coarse steps moves between its supported levels, so a request
        // cannot snap back to the level it started from.
        let forward = by > 0;
        let candidates: Vec<u8> = self
            .steps
            .iter()
            .copied()
            .filter(|&step| {
                if forward {
                    step > self.level
                } else {
                    step < self.level
                }
            })
            .collect();
        let count = by.unsigned_abs() as usize;
        let target = if forward {
            candidates.get(count - 1).or_else(|| candidates.last())
        } else {
            candidates
                .iter()
                .rev()
                .nth(count - 1)
                .or_else(|| candidates.first())
        };
        if let Some(&target) = target {
            self.set(i32::from(target));
        }
    }

    fn wheel(&mut self, ticks: f32) {
        self.armed = false;
        if self.mode == Mode::Loading || self.mode == Mode::None {
            self.wheel_remainder = 0.0;
            return;
        }
        if !ticks.is_finite() {
            return;
        }
        self.wheel_remainder += (ticks * 2.0).clamp(-100.0, 100.0);
        let steps = self.wheel_remainder.trunc() as i32;
        self.wheel_remainder -= steps as f32;
        if steps != 0 {
            self.step(steps);
        }
    }
}

pub fn spec() -> AppSpec<State> {
    AppSpec {
        on_key: Some(on_key),
        families: ("Segoe UI Variable Text", "Consolas"),
        ..AppSpec::new(
            "Rustyslide",
            (WIDTH, HEIGHT),
            || State {
                level: 0,
                mode: Mode::Loading,
                touched: false,
                awaiting: false,
                steps: Vec::new(),
                armed: false,
                wheel_remainder: 0.0,
                revision: 0,
                write_failed: false,
                unavailable: false,
            },
            view,
        )
    }
}

fn on_key(state: &mut State, event: &KeyEvent, _: &mut Tx) -> bool {
    match event.key {
        Key::Escape if state.armed => state.armed = false,
        Key::Escape => crate::hide_popup(),
        Key::Left | Key::Down => state.step(-1),
        Key::Right | Key::Up => state.step(1),
        Key::PageDown => state.step(-10),
        Key::PageUp => state.step(10),
        Key::Home => {
            state.set(0);
        }
        Key::End => {
            state.set(100);
        }
        _ => return false,
    }
    true
}

fn view(state: &State, cx: &mut Cx<State>) -> El {
    let theme = tok::theme(cx.system_dark());
    let caption = if state.write_failed {
        "Brightness change failed"
    } else if state.unavailable {
        "Some displays unavailable"
    } else {
        match state.mode {
            Mode::Loading | Mode::Sdr => "Brightness",
            Mode::Hdr => "Brightness · HDR",
            Mode::Mixed => "Brightness · SDR + HDR",
            Mode::None => "No display (enable DDC/CI)",
        }
    };
    col()
        .key("popup")
        .w_full()
        .h_full()
        .fill(theme.bg)
        .px(PAD)
        .py(12.0)
        .gap(8.0)
        .on_wheel(|s: &mut State, e: WheelEvent, _| {
            s.wheel(e.ticks.unwrap_or(e.dy / 40.0));
            true
        })
        .child(
            row()
                .key("header")
                .h(BUTTON)
                .gap(8.0)
                .center_y()
                .child(
                    text(caption)
                        .key("caption")
                        .font(type_::LABEL)
                        .color(theme.text_secondary),
                )
                .child(spacer())
                .child(power_button(state.armed, theme)),
        )
        .child(
            row()
                .key("controls")
                .h(ROW)
                .gap(GAP)
                .center_y()
                .child(sun(theme))
                .child(slider(state, theme, cx.accent()))
                .child(
                    row().key("value").size(VALUE, ROW).center().child(
                        text(state.level.to_string())
                            .font(type_::TITLE)
                            .color(theme.text),
                    ),
                ),
        )
}

/// Turns the displays off, but only on the second click.
fn power_button(armed: bool, theme: tok::Theme) -> El {
    let button = row()
        .key("power")
        .role("button")
        .focusable(true)
        .press_on_return()
        .focus_ring(2.0, 2.0, theme.text)
        .h(BUTTON)
        .center()
        .radius(BUTTON / 2.0)
        .on_press(|s: &mut State| {
            if s.press_power() {
                crate::turn_off_displays();
            }
        });
    if armed {
        button
            .label("Confirm turning off the display")
            .px(10.0)
            .fill(oklch(0.55, 0.19, 27.0))
            .child(
                text("Turn off?")
                    .font(type_::LABEL)
                    .color(rune::Color::WHITE),
            )
    } else {
        button
            .label("Turn off display")
            .w(BUTTON)
            .hover_fill(theme.control_off)
            .child(icon(&POWER_SYMBOL, POWER).color(theme.text_secondary))
    }
}

/// A ring open at the top with a bar through the gap. An icon rather than a painted shape,
/// whose strokes come out with visibly stepped edges at this size.
/// The ring is two mirrored halves: as a single arc its sides anti-alias differently.
static POWER_SYMBOL: Icon = Icon::svg(
    "power",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M12 2.5v9M6.6 6.8A8.5 8.5 0 0 0 12 21.865M17.4 6.8A8.5 8.5 0 0 1 12 21.865"/></svg>"#,
);

fn circle(x: f32, y: f32, diameter: f32) -> El {
    el().size(diameter, diameter)
        .radius(diameter / 2.0)
        .absolute(x - diameter / 2.0, y - diameter / 2.0)
}

fn sun(theme: tok::Theme) -> El {
    let centre = ICON / 2.0;
    let mut icon = el()
        .key("sun")
        .size(ICON, ICON)
        .child(circle(centre, centre, 7.0).key("disc").fill(theme.text));
    for i in 0..8 {
        let angle = i as f32 * std::f32::consts::FRAC_PI_4;
        let (x, y) = (centre + angle.cos() * 7.5, centre + angle.sin() * 7.5);
        icon = icon.child(circle(x, y, 2.0).key(format!("ray{i}")).fill(theme.text));
    }
    icon
}

fn slider(state: &State, theme: tok::Theme, accent: rune::Color) -> El {
    let middle = ROW / 2.0;
    let x = THUMB / 2.0 + f32::from(state.level) / 100.0 * (TRACK - THUMB);
    let rail = |width: f32| {
        el().size(width, RAIL)
            .radius(RAIL / 2.0)
            .absolute(0.0, middle - RAIL / 2.0)
    };
    el().key("slider")
        .role("slider")
        .label("Brightness")
        .focusable(true)
        .focus_ring(2.0, 2.0, accent)
        .range_value(f64::from(state.level), 0.0, 100.0)
        .range_step(1.0)
        .on_step(|s: &mut State, step, _| s.step(step))
        .on_set_value(|s: &mut State, value, _| {
            s.set(value.round() as i32);
        })
        .size(TRACK, ROW)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| {
            if !d.cancelled() && d.w > THUMB {
                if d.phase == Phase::Down {
                    d.data = grab_offset(s.level, d.w, d.x);
                    let thumb = THUMB / 2.0 + f32::from(s.level) / 100.0 * (d.w - THUMB);
                    d.data_xy[0] = if (d.x - thumb).abs() <= THUMB / 2.0 {
                        1.0
                    } else {
                        0.0
                    };
                }
                if d.data_xy[0] == 1.0
                    && (d.phase == Phase::Down || (d.phase == Phase::Up && d.dx == 0.0))
                {
                    return;
                }
                let fraction = (d.x - d.data - THUMB / 2.0) / (d.w - THUMB);
                // A fast mouse moves far more often than the value changes; rebuilding
                // the view for each of those moves would burn CPU for identical frames.
                if !s.set((fraction * 100.0).round() as i32) && d.phase == Phase::Move {
                    tx.live_only();
                }
            }
        })
        .child(rail(TRACK).key("rail").fill(theme.control_off))
        .child(rail(x).key("filled").fill(accent))
        .child(
            circle(x, middle, THUMB)
                .key("thumb")
                .fill(theme.knob)
                .border(1.0, theme.edge),
        )
        .child(circle(x, middle, DOT).key("dot").fill(accent))
}

fn grab_offset(level: u8, width: f32, x: f32) -> f32 {
    let thumb = THUMB / 2.0 + f32::from(level) / 100.0 * (width - THUMB);
    if (x - thumb).abs() <= THUMB / 2.0 {
        x - thumb
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        (spec().init)()
    }

    #[test]
    fn power_needs_a_second_click() {
        let mut s = state();
        assert!(!s.press_power());
        assert!(s.press_power());
        assert!(!s.press_power(), "a confirmed click disarms the button");
    }

    #[test]
    fn other_input_disarms_the_power_button() {
        let mut s = state();
        s.press_power();
        s.step(1);
        assert!(!s.press_power());

        s.reopen();
        assert!(!s.press_power());
    }

    #[test]
    fn first_set_to_current_level_still_sends_command() {
        let mut s = state();
        s.report(Some(70), Mode::Sdr, vec![]);
        s.reopen();
        // Same value as currently displayed, but before a pending Refresh completes:
        // must still send Set(70) so hardware matches the user's choice.
        assert_eq!(s.apply_set(70), (false, Some(70)));
        assert!(s.touched);
        // Subsequent identical moves while already touched must not spam commands.
        assert_eq!(s.apply_set(70), (false, None));
        s.report(Some(30), Mode::Sdr, vec![]);
        assert_eq!(s.level, 70);
    }

    #[test]
    fn relative_input_waits_for_a_reading() {
        let mut s = state();
        s.step(1);
        assert!(!s.touched);
        s.report(Some(90), Mode::Sdr, vec![]);
        assert_eq!(s.level, 90);
        s.step(1);
        assert_eq!(s.level, 91);
    }

    #[test]
    fn coarse_steps_move_relative_input_between_supported_levels() {
        let mut s = state();
        s.report(Some(50), Mode::Sdr, vec![50, 100]);
        // A panel that only holds 50% and 100% snaps every request to one of them.
        let snap = |requested: u8| if requested < 75 { 50 } else { 100 };
        for _ in 0..5 {
            s.step(1);
            let applied = snap(s.level);
            s.write_result(s.revision, Some(applied), false);
        }
        assert_eq!(
            s.level, 100,
            "repeated presses keep moving instead of snapping back"
        );
        s.step(-1);
        assert_eq!(s.level, 50);
        s.step(-1);
        assert_eq!(s.level, 50, "already at the lowest supported level");
    }

    #[test]
    fn multiple_steps_jump_to_the_extreme_when_steps_run_out() {
        let mut s = state();
        s.report(Some(50), Mode::Sdr, vec![0, 50, 100]);
        s.step(10);
        assert_eq!(s.level, 100);
        s.step(-10);
        assert_eq!(s.level, 0);
    }

    #[test]
    fn grabbing_thumb_preserves_pointer_offset() {
        let centre = TRACK / 2.0;
        assert_eq!(grab_offset(50, TRACK, centre + 9.0), 9.0);
        assert_eq!(grab_offset(50, TRACK, centre + 11.0), 0.0);
        let mut initial = state();
        initial.report(Some(50), Mode::Sdr, vec![]);
        let mut rt = rune::Runtime::new(initial, view, (WIDTH, HEIGHT), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        let (x, y) = rt.find("slider").unwrap();
        rt.pointer_down(x + 9.0, y);
        rt.frame(0.0);
        assert_eq!(rt.state.level, 50);
        assert!(!rt.state.touched);
        rt.pointer_up(x + 9.0, y);
        rt.frame(0.0);
        assert_eq!(rt.state.level, 50);
        assert!(!rt.state.touched);
        rt.pointer_down(x + 9.0, y);
        rt.pointer_move(x + 19.0, y);
        rt.frame(0.0);
        assert!(rt.state.level > 50);
        rt.pointer_up(x + 19.0, y);
        rt.frame(0.0);
    }

    #[test]
    fn wheel_accumulates_fractional_and_multiple_notches() {
        let mut s = state();
        s.report(Some(50), Mode::Sdr, vec![]);
        s.wheel(0.25);
        assert_eq!(s.level, 50);
        s.wheel(0.25);
        assert_eq!(s.level, 51);
        s.wheel(3.0);
        assert_eq!(s.level, 57);
        s.press_power();
        s.wheel(0.1);
        assert!(!s.armed);

        let mut initial = state();
        initial.report(Some(50), Mode::Sdr, vec![]);
        let mut rt = rune::Runtime::new(initial, view, (WIDTH, HEIGHT), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        let mut wheel = WheelEvent::default();
        wheel.x = WIDTH / 2.0;
        wheel.y = HEIGHT / 2.0;
        wheel.dy = 1.0;
        wheel.ticks = Some(0.25);
        rt.wheel_event(wheel);
        rt.frame(0.0);
        rt.wheel_event(wheel);
        rt.frame(0.0);
        assert_eq!(rt.state.level, 51);
        wheel.ticks = Some(3.0);
        rt.wheel_event(wheel);
        rt.frame(0.0);
        assert_eq!(rt.state.level, 57);
    }

    #[test]
    fn write_results_only_update_the_current_request() {
        let mut s = state();
        s.report(Some(60), Mode::Sdr, vec![]);
        s.set(37);
        let first = s.revision;
        s.set(80);
        let second = s.revision;
        s.write_result(first, Some(40), true);
        assert_eq!(s.level, 80);
        assert!(!s.write_failed);
        s.write_result(second, Some(75), false);
        assert_eq!(s.level, 75);
        s.write_result(second, Some(60), true);
        assert_eq!(s.level, 60);
        assert!(s.write_failed);
    }

    #[test]
    fn topology_refresh_does_not_discard_a_newer_input() {
        let mut s = state();
        s.report(Some(50), Mode::Sdr, vec![]);
        s.set(60);
        let old = s.revision;
        s.set(70);
        s.topology_changed(old);
        s.report(Some(20), Mode::Sdr, vec![]);
        assert_eq!(s.level, 70);
        // Once the newest write reports back, a matching refresh lets reads win again.
        s.write_result(s.revision, Some(70), false);
        s.topology_changed(s.revision);
        s.report(Some(30), Mode::Sdr, vec![]);
        assert_eq!(s.level, 30);
    }

    #[test]
    fn a_write_in_flight_survives_reopen_and_a_stale_read() {
        let mut s = state();
        s.report(Some(50), Mode::Sdr, vec![]);
        s.set(100);
        let revision = s.revision;
        // The popup reopens while the write is still on its way; the refresh reads the old
        // level because the write has not taken effect yet.
        s.reopen();
        s.report(Some(50), Mode::Sdr, vec![]);
        assert_eq!(
            s.level, 100,
            "a stale read must not pull back the requested level"
        );
        // The completion applies even though the reopen cleared `touched`.
        s.write_result(revision, Some(100), false);
        assert_eq!(s.level, 100);
        assert!(!s.write_failed);
        // Relative input starts from the confirmed level.
        s.step(-1);
        assert_eq!(s.level, 99);
    }

    #[test]
    fn reopen_without_a_pending_write_lets_the_next_read_win() {
        let mut s = state();
        s.report(Some(50), Mode::Sdr, vec![]);
        s.set(100);
        s.write_result(s.revision, Some(100), false);
        s.reopen();
        // Changed elsewhere while the popup was closed: the fresh read must show it.
        s.report(Some(30), Mode::Sdr, vec![]);
        assert_eq!(s.level, 30);
    }

    #[test]
    fn a_request_no_display_could_take_does_not_block_later_reads() {
        let mut s = state();
        s.report(Some(50), Mode::Sdr, vec![]);
        s.set(100);
        let revision = s.revision;
        // The worker found no display to take the request and reports it as unanswered.
        s.request_unanswered(revision);
        assert!(s.write_failed);
        // Reads win again immediately, without waiting for a reopen or a completion.
        s.report(Some(30), Mode::Sdr, vec![]);
        assert_eq!(s.level, 30);
        s.step(-1);
        assert_eq!(s.level, 29);
    }

    #[test]
    fn an_abandoned_deferred_request_releases_the_popup_end_to_end() {
        let mut s = state();
        s.report(Some(50), Mode::Sdr, vec![]);
        s.set(100);
        let revision = s.revision;
        // The request waits for a panel scan; a reopen before it finishes still ignores reads.
        s.reopen();
        s.report(Some(30), Mode::Sdr, vec![]);
        assert_eq!(s.level, 100, "the pending write still blocks readings");
        // The scan finishes without the panel; the worker reports the request as unanswered
        // (the worker side is covered in main.rs).
        s.request_unanswered(revision);
        // The display that is present now is read normally.
        s.report(Some(30), Mode::Sdr, vec![]);
        assert_eq!(s.level, 30);
        s.step(-1);
        assert_eq!(s.level, 29);
    }

    #[test]
    fn a_gone_displays_completion_resyncs_to_a_present_display() {
        let mut s = state();
        s.report(Some(50), Mode::Sdr, vec![]);
        s.set(100);
        let revision = s.revision;
        // The display is replaced mid-write; the refresh read must not win while the write is
        // still in flight.
        s.topology_changed(revision);
        s.report(Some(30), Mode::Sdr, vec![]);
        assert_eq!(s.level, 100);
        // The gone display's completion re-syncs the popup to the display that is present.
        s.write_result(revision, Some(30), false);
        assert_eq!(s.level, 30);
        s.step(-1);
        assert_eq!(s.level, 29);
    }

    #[test]
    fn keyboard_and_accessibility_can_reach_popup_controls() {
        use rune::rune_a11y::{Action, ActionData};
        use rune::{Env, Mods, Runtime};
        let mut initial = state();
        initial.report(Some(50), Mode::Sdr, vec![]);
        let mut rt = Runtime::new(initial, view, (WIDTH, HEIGHT), Env::new(true, 1.0));
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        for key in ["power", "slider"] {
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.key.as_deref() == Some(key) && e.focusable)
            );
        }
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("power") && e.focused)
        );
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(rt.state.armed); // Only the first activation: never turn a display off in tests.
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("slider") && e.focused)
        );
        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        });
        rt.frame(0.0);
        assert_eq!(rt.state.level, 51);
        assert!(rt.accessibility_action(
            "slider",
            Action::SetValue,
            Some(ActionData::NumericValue(73.0))
        ));
        rt.frame(0.0);
        assert_eq!(rt.state.level, 73);
        assert!(!rt.state.armed);
    }

    #[test]
    fn warning_captions_do_not_overlap_power_confirmation() {
        for failure in [true, false] {
            let mut initial = State::demo(true);
            initial.write_failed = failure;
            initial.unavailable = !failure;
            let mut rt =
                rune::Runtime::new(initial, view, (WIDTH, HEIGHT), rune::Env::new(true, 1.0));
            rt.frame(0.0);
            let elements = rt.elements();
            let caption = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("caption"))
                .unwrap();
            let power = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("power"))
                .unwrap();
            assert!(caption.rect[0] + caption.rect[2] <= power.rect[0]);
        }
    }
}
