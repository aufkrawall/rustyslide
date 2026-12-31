# Overview

Rustyslide is a Windows 11 tray application with a Rune CPU-rendered popup. The revision of Rune
and Windows dependencies are declared in `Cargo.toml`; the popup and monitor worker live in
`src/ui.rs` and `src/main.rs`. Monitor handles and the WMI backlight service are in
`src/display.rs` and `src/backlight.rs`.

The normal verification commands are `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
and `cargo test`. `cargo run --example probe` reads monitor state without changing brightness;
`cargo run --example shot -- out.png dark [armed]` renders the popup offscreen. The release
workflow is `pwsh tools/package.ps1`; packaging regression checks are in `tools/test-package*.ps1`.

See [display control](display-control.md) for cross-thread behavior and limitations.
