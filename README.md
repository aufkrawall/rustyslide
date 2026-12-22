# rustyslide

A tray brightness slider for Windows 11. Click the tray icon, drag, done.

- **SDR mode:** sets the monitor's backlight over DDC/CI (enable DDC/CI in the monitor's menu).
- **HDR mode:** sets Windows' "SDR content brightness", since monitors usually lock DDC/CI in HDR.
  HDR content itself has no brightness control in Windows.
- One slider drives all monitors.
- Mouse drag, mouse wheel, arrow keys, Page Up/Down, Home/End. Escape or clicking elsewhere closes.
- Right-click the icon for "Start with Windows" and "Exit".

## Build

    cargo build --release

The result is `target\release\rustyslide.exe`. Put it somewhere permanent before enabling
"Start with Windows", which records the exe's current path.

The UI is [Rune](https://github.com/anomalyco/rune) (pre-release, pinned by revision) with
`CpuFirst::Only`, so it draws on the CPU. Rune still links its GPU code, and needs a newer compiler
than Rust 1.98 (built with nightly 1.100.0, 2026-08-25).

## Limits

- Laptop internal panels use WMI, not DDC/CI, and are not supported.
- Setting the HDR level uses an undocumented Windows call.

`cargo run --example probe` lists the monitors the app can drive, without changing anything.
