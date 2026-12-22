//! Lists what the app can drive: `cargo run --example probe`. Changes nothing.
#[path = "../src/display.rs"]
#[allow(dead_code)]
mod display;

fn main() {
    let started = std::time::Instant::now();
    let monitors = display::enumerate();
    println!(
        "{} controllable monitor(s) in {:?}",
        monitors.len(),
        started.elapsed()
    );
    for (i, m) in monitors.iter().enumerate() {
        let path = if m.is_hdr() {
            "HDR (SDR content brightness)"
        } else {
            "SDR (DDC/CI)"
        };
        println!("  #{i}: {path}, level {}", m.level);
    }
}
