//! Lists what the app can drive: `cargo run --example probe`. Changes nothing.
#[path = "../src/display.rs"]
#[allow(dead_code)]
mod display;

fn bounded<T: Send + 'static>(
    wait: std::time::Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, std::sync::mpsc::RecvTimeoutError> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver.recv_timeout(wait)
}

fn main() {
    let started = std::time::Instant::now();
    let monitors = display::enumerate(std::time::Duration::from_secs(60), || {}).monitors;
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
    match bounded(std::time::Duration::from_secs(60), display::backlight::scan) {
        Ok(Ok(found)) => {
            for panel in &found.panels {
                println!("WMI panel: {}, level {}", panel.instance, panel.level);
            }
            for e in &found.skipped {
                println!("WMI panel skipped: {e}");
            }
            println!("{} WMI panel(s)", found.panels.len());
        }
        Ok(Err(e)) => println!("WMI error: {e}"),
        Err(e) => println!("WMI scan did not finish: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_timeout_does_not_wait_for_a_stuck_provider() {
        let (release, gate) = std::sync::mpsc::channel();
        let result = bounded(std::time::Duration::ZERO, move || gate.recv());
        assert!(matches!(
            result,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        release.send(()).unwrap();
    }
}
