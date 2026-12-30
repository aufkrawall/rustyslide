//! Lists what the app can drive: `cargo run --example probe`. Changes nothing.
#[path = "../src/display.rs"]
#[allow(dead_code)]
mod display;

fn main() {
    let started = std::time::Instant::now();
    let monitors = display::enumerate(std::time::Duration::from_secs(60), || {});
    println!(
        "{} controllable monitor(s) in {:?}",
        monitors.len(),
        started.elapsed()
    );
    for (i, m) in monitors.iter().enumerate() {
        let path = if m.is_built_in() {
            "built-in panel (WMI)"
        } else if m.is_hdr() {
            "HDR (SDR content brightness)"
        } else {
            "SDR (DDC/CI)"
        };
        println!("  #{i}: {path}, level {}", m.level);
    }
    // A built-in panel is only driven if its name equals that of an active display.
    for path in display::active_paths() {
        println!("active display: {}", path.instance);
    }
    match display::backlight::scan() {
        Ok(found) => {
            for panel in &found.panels {
                println!("WMI panel: {}, level {}", panel.instance, panel.level);
            }
            for e in &found.skipped {
                println!("WMI panel skipped: {e}");
            }
            println!("{} WMI panel(s)", found.panels.len());
        }
        Err(e) => println!("WMI error: {e}"),
    }
}
