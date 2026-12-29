//! Renders the popup offscreen to a PNG, for the README and for checking layout changes:
//! `cargo run --example shot -- out.png dark [armed]`
#[path = "../src/ui.rs"]
#[allow(dead_code)]
mod ui;

use rune::App;

pub enum Command {
    Set(u8),
}

fn send(_: Command) {}
fn hide_popup() {}
fn turn_off_displays() {}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, theme, rest @ ..] = args.as_slice() else {
        eprintln!("usage: shot <out.png> <dark|light> [armed]");
        std::process::exit(2);
    };
    let mut spec = ui::spec();
    spec.init = if rest.first().is_some_and(|a| a == "armed") {
        || ui::State::demo(true)
    } else {
        || ui::State::demo(false)
    };
    App::new(spec)
        .args(["shot", "--snap", out, "--theme", theme].map(String::from))
        .run();
}
