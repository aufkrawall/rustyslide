//! The popup: a caption and one slider, in the style of a Windows 11 flyout.

use rune::tok::{self, type_};
use rune::{
    AppSpec, Cx, Drag, El, Key, KeyEvent, LineCap, Path, Phase, Shape, Tx, WheelEvent, col, el,
    oklch, row, spacer, text,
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
const POWER: f32 = 14.0;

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
    /// The power button was clicked once and waits for the confirming click.
    armed: bool,
}

impl State {
    /// A fixed state for `examples/shot.rs`.
    #[cfg(debug_assertions)]
    #[allow(dead_code)]
    pub fn demo(armed: bool) -> Self {
        State {
            level: 70,
            mode: Mode::Hdr,
            touched: false,
            armed,
        }
    }

    pub fn report(&mut self, level: Option<u8>, mode: Mode) {
        self.mode = mode;
        if let (Some(level), false) = (level, self.touched) {
            self.level = level;
        }
    }

    /// A new popup session: the next monitor read wins again.
    pub fn reopen(&mut self) {
        self.touched = false;
        self.armed = false;
    }

    /// True on the confirming click; the first one only arms the button.
    fn press_power(&mut self) -> bool {
        self.armed = !self.armed;
        !self.armed
    }

    /// True when the shown value changed.
    fn set(&mut self, level: i32) -> bool {
        let level = level.clamp(0, 100) as u8;
        self.touched = true;
        self.armed = false;
        if level == self.level {
            return false;
        }
        self.level = level;
        crate::send(crate::Command::Set(level));
        true
    }

    fn step(&mut self, by: i32) {
        self.set(i32::from(self.level) + by);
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
                armed: false,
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
    let caption = match state.mode {
        Mode::Loading | Mode::Sdr => "Brightness",
        Mode::Hdr => "Brightness · HDR",
        Mode::Mixed => "Brightness · SDR + HDR",
        Mode::None => "No adjustable display (enable DDC/CI)",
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
            if e.dy != 0.0 {
                s.step(if e.dy > 0.0 { 2 } else { -2 });
            }
            true
        })
        .child(
            row()
                .key("header")
                .h(BUTTON)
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
            .child(
                el().size(POWER, POWER)
                    .shape(power_symbol(theme.text_secondary)),
            )
    }
}

/// A ring open at the top with a bar through the gap.
fn power_symbol(color: rune::Color) -> Shape {
    const WIDTH: f32 = 1.6;
    const GAP: f32 = 0.75;
    let centre = POWER / 2.0;
    let top = -std::f32::consts::FRAC_PI_2;
    let ring = Path::arc(
        [centre, centre + 0.5],
        5.5,
        top + GAP,
        top + std::f32::consts::TAU - GAP,
    );
    Shape::new()
        .stroke_path(&ring, WIDTH, LineCap::Round, color)
        .line(
            [centre, 1.0],
            [centre, centre],
            WIDTH,
            LineCap::Round,
            color,
        )
}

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
        .size(TRACK, ROW)
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| {
            if !d.cancelled() {
                let fraction = (d.x - THUMB / 2.0) / (d.w - THUMB);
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
}
