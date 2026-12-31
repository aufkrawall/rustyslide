<p align="center">
  <img src="assets/icon.png" width="128" alt="rustyslide icon">
</p>

<h1 align="center">rustyslide</h1>

<p align="center">A tray brightness slider for Windows 11, for SDR and HDR monitors.</p>

<p align="center">
  <img src="assets/popup-dark.png" width="320" alt="The popup with its brightness slider and power button">
</p>

Click the tray icon, drag, done.

## Features

- **SDR mode:** sets the monitor's backlight over DDC/CI (enable DDC/CI in the monitor's menu).
- **HDR mode:** sets Windows' "SDR content brightness", since monitors usually lock DDC/CI in HDR.
  HDR content itself has no brightness control in Windows.
- **Laptop panels:** sets the built-in panel's backlight over WMI, in SDR and HDR mode. Not yet
  tested on a real laptop.
- One slider drives all monitors, including a laptop panel next to external ones.
- **Power button:** turns the displays off after a second, confirming click. Mouse or keyboard
  input wakes them.
- Mouse drag, mouse wheel, arrow keys, Page Up/Down, Home/End. Escape or clicking elsewhere closes.
- Follows the light and dark theme.
- Right-click the tray icon for "Start with Windows" and "Exit".

## Install

1. Download the zip from the [latest release](https://github.com/aufkrawall/rustyslide/releases/latest).
2. Unpack it to a permanent place. "Start with Windows" records the exe's current path.
3. Run `rustyslide.exe`. The sun icon appears in the tray (possibly in the overflow area).

The exe is not code-signed, so Windows SmartScreen may warn on the first start. Each release comes
with a SHA-256 checksum, and you can build it yourself.

To uninstall, turn off "Start with Windows", choose "Exit" and delete the folder.

## Limits

- Laptop panels need a driver that offers Windows' own brightness control. `cargo run --example
  probe` shows whether the panel is found.
- Setting the HDR level uses an undocumented Windows call, which a Windows update could break.
- The power button does what Windows' screen timeout does. On PCs with Modern Standby that can
  also start standby.

## Build

    cargo build --release

This needs the MSVC build tools with the Windows SDK, and a Rust compiler newer than 1.98 (built
with nightly, December 2026). The result is `target\release\rustyslide.exe`. The build script finds
`rc.exe` in the installed Windows SDK; set `RC_PATH` to the resource compiler's path to override
discovery.

`pwsh tools/package.ps1` builds the release zip and keeps local paths out of the exe.

| Command | Purpose |
|---|---|
| `cargo test` | Unit tests (`-- --include-ignored` adds the ones that need WMI and a monitor) |
| `cargo run --example probe` | List the monitors the app can drive, without changing anything |
| `cargo run --example shot -- out.png dark` | Render the popup to a PNG |
| `python tools/make-icon.py` | Regenerate the icon images (needs Pillow) |

The UI is [Rune](https://github.com/anomalyco/rune) (pre-release, pinned by revision) with
`CpuFirst::Only`, so it draws on the CPU.

## License

[MIT](LICENSE). Release zips include the licenses of the bundled dependencies.
