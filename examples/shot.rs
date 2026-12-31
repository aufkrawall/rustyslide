//! Renders the popup offscreen to a PNG, for the README and for checking layout changes:
//! `cargo run --example shot -- out.png dark [armed] [rune flags]`
//! `--scale 1.5 --cpu-boot DIR` also paints it with the CPU painter the app uses.
#[path = "../src/ui.rs"]
#[allow(dead_code)]
mod ui;

use rune::App;

pub enum Command {
    Set { level: u8, revision: u64 },
}

fn send(_: Command) {}
fn hide_popup() {}
fn turn_off_displays() {}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, theme, rest @ ..] = args.as_slice() else {
        eprintln!("usage: shot <out.png> <dark|light> [armed] [rune flags]");
        std::process::exit(2);
    };
    let mut spec = ui::spec();
    let armed = rest.first().is_some_and(|a| a == "armed");
    spec.init = if armed {
        || ui::State::demo(true)
    } else {
        || ui::State::demo(false)
    };
    App::new(spec)
        .args(
            ["shot", "--snap", out, "--theme", theme]
                .map(String::from)
                .into_iter()
                .chain(rest.iter().skip(usize::from(armed)).cloned()),
        )
        .run();
}
