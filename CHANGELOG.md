# Changelog

## Unreleased

### Fixed

- **Release license notices:** generate notices from Cargo's normal, non-proc-macro graph so
  dev-only and compiler-only crates no longer inflate the release zip's third-party license list.

### Removed

- **Build dependencies:** replace `winresource` with local Rust generation of the icon and version
  resource, removing the crate and its transitive build-only dependencies without changing the
  executable metadata or icon.

## 0.2.0

Laptop panel support and brightness sync fixes.

### New

- **Laptop panels:** the slider now also sets the backlight of built-in panels, over WMI. Not yet
  tested on a real laptop.

### Fixed

- **Blocked panel scans:** a deferred request whose panel leaves the display topology while its
  WMI scan is still blocked is reported as unanswered, so the popup stops ignoring readings.
- **Abandoned panel requests:** a request deferred for a panel whose scan finishes without it is
  reported as unanswered when no other display took it, so the popup stops ignoring readings.
- **WMI output detection:** an unexpected failure inspecting a method's output signature is
  reported as an error instead of being read as a void method.
- **Display disconnect mid-write:** when a written display disappears before its write
  completes, the popup re-syncs to a display that is present instead of keeping the
  disconnected display's requested level.
- **Requests without a display:** a brightness request that reaches no available display is
  reported as unanswered instead of leaving the popup waiting, so later readings are no longer
  ignored.
- **Popup reopen:** a write that completes after the popup was reopened still updates the
  slider, and a monitor read taken before the write took effect cannot pull the level back.
- **Coarse brightness steps:** keyboard, wheel, and accessibility adjustments move between a
  display's supported levels instead of requesting values that snap back to the current one.
- **WMI brightness writes:** a provider that declares `WmiSetBrightness` without the documented
  return value no longer reports successful laptop-panel writes as failures.
- **Brightness writes:** report failed DDC, HDR, and WMI writes and show supported laptop-panel
  brightness steps instead of assuming every requested value was applied.
- **Delayed laptop panels:** retain pending changes across popup refreshes and apply them only to the
  panel for which they were chosen, without changing unrelated newly connected monitors.
- **Mirrored displays:** avoid duplicate DDC writes to displays already controlled through HDR or WMI;
  skip ambiguous physical-monitor matches rather than guessing.
- **HDR detection:** avoid falling back to DDC/CI for an HDR display when its white-level read fails.
- **Display changes:** refresh monitor handles when displays or HDR modes change while the popup is open.
- **Startup input:** wait for a monitor reading before applying relative brightness adjustments.
- **Slider thumb:** prevent the slider from jumping when the thumb is grabbed off center.
- **Mouse wheel:** account for fractional and multiple wheel notches when adjusting brightness.
- **Keyboard and accessibility:** make the slider and power button focusable, expose slider values to
  assistive technology, and allow keyboard activation of the power confirmation.
- **Start with Windows:** direct users to Startup apps when Windows requires approval, and report
  errors changing the setting.
- **Shutdown:** release the tray lock before waiting for its thread to exit.
- **Monitor probe:** bound the diagnostic WMI scan so a stuck provider cannot hang the probe indefinitely.
- **Release packaging:** use Cargo's configured output directory and detect UTF-8 encoded local paths in the executable.
- **Slider and display sync:** fixed cases where moving the slider before a pending monitor refresh
  finished—or reopening the popup while a write was still queued—left the slider and monitors out of
  sync, or kept the popup stuck on "No display" after monitors reappeared.
- **Mirrored HDR + SDR displays:** fixed cloned setups dropping the SDR monitor when paired with an
  HDR display, and retried display-config queries when topology changes mid-read.
- **Display math and FFI:** zero-initialized padding in the HDR white-level request, rounded HDR
  white levels to the nearest percent, and avoided `u32` overflow on DDC/CI conversions.
- **Popup layout and Win32 cleanup:** shortened the no-display caption so it no longer collides with
  the armed "Turn off?" button, freed the `uxtheme.dll` handle on each tray menu open, guarded
  fallback popup positioning when monitor info fails, and fixed release builds of `examples/shot.rs`.

## 0.1.0

First public release.

### New

- **Brightness slider:** one tray slider for all monitors, over DDC/CI in SDR mode and Windows'
  SDR content brightness in HDR mode.
- **Power button:** turns the displays off after a confirming second click.
- **Tray menu:** "Start with Windows" and "Exit".
- **App icon:** the exe and the project now have their own icon.
