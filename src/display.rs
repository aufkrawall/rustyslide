//! Per-monitor brightness. SDR mode drives the panel over DDC/CI; HDR mode drives Windows'
//! "SDR content brightness" (SDR white level), since monitors usually lock DDC there. Built-in
//! laptop panels have a backlight control of their own that works in both modes.

#[path = "backlight.rs"]
pub mod backlight;

use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use windows_sys::Win32::Devices::Display::*;
use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, GetLastError, LPARAM, LUID, RECT,
};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::core::BOOL;

/// VCP code 0x10: luminance.
const VCP_BRIGHTNESS: u8 = 0x10;
/// Undocumented, what the Settings app uses to move the HDR "SDR content brightness" slider.
const SET_SDR_WHITE_LEVEL: i32 = -18;
/// `DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2` (Windows 11 24H2).
const GET_ADVANCED_COLOR_INFO_2: i32 = 15;
const COLOR_MODE_HDR: u32 = 2;
static SCAN_FAILURES: AtomicUsize = AtomicUsize::new(0);
static AMBIGUOUS_GROUPS: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
struct AdvancedColorInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
    color_encoding: i32,
    bits_per_color_channel: u32,
    active_color_mode: u32,
}

#[repr(C)]
struct SetSdrWhiteLevel {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    level: u32,
    final_value: u8,
    _pad: [u8; 3],
}

// One value per monitor, so the size gap between variants costs nothing worth boxing for.
#[allow(clippy::large_enum_variant)]
enum Target {
    /// HDR is on: `level` 1000 = 80 nits, the Settings slider spans 1000..=6000.
    Hdr {
        adapter: LUID,
        id: u32,
    },
    Ddc {
        handle: PHYSICAL_MONITOR,
        max: u32,
    },
    Backlight(backlight::Panel),
}

pub struct Monitor {
    target: Target,
    /// 0..=100
    pub level: u8,
}

impl Monitor {
    pub fn is_hdr(&self) -> bool {
        matches!(self.target, Target::Hdr { .. })
    }

    /// For the probe example.
    #[allow(dead_code)]
    pub fn is_built_in(&self) -> bool {
        matches!(self.target, Target::Backlight(_))
    }

    pub fn panel_instance(&self) -> Option<&str> {
        match &self.target {
            Target::Backlight(panel) => Some(&panel.instance),
            _ => None,
        }
    }

    /// The percentages this display can hold; empty when every percent works.
    pub fn steps(&self) -> Vec<u8> {
        match &self.target {
            Target::Hdr { .. } => Vec::new(),
            Target::Ddc { max, .. } => ddc_steps(*max),
            Target::Backlight(panel) => panel.steps().to_vec(),
        }
    }

    /// Returns the applied level, or `None` when a WMI write is still in flight.
    pub fn set(
        &mut self,
        percent: u8,
        complete: backlight::WriteCallback,
    ) -> Result<Option<u8>, String> {
        let percent = percent.min(100);
        let result = match &self.target {
            Target::Hdr { adapter, id } => {
                let request = SetSdrWhiteLevel {
                    header: header(
                        SET_SDR_WHITE_LEVEL,
                        size_of::<SetSdrWhiteLevel>(),
                        *adapter,
                        *id,
                    ),
                    level: 1000 + u32::from(percent) * 50,
                    final_value: 1,
                    _pad: [0; 3],
                };
                // SAFETY: the header's size matches the struct it starts.
                let status = unsafe { DisplayConfigSetDeviceInfo(&request.header) };
                hdr_write_result(status, percent)
            }
            Target::Ddc { handle, max } => {
                let value = percent_to_ddc(percent, *max);
                // SAFETY: the handle stays open until `Drop`.
                let ok =
                    unsafe { SetVCPFeature(handle.hPhysicalMonitor, VCP_BRIGHTNESS, value) } != 0;
                let error = if ok { 0 } else { unsafe { GetLastError() } };
                ddc_write_result(ok, error, value, *max)
            }
            Target::Backlight(panel) => panel.set(percent, complete).map(|()| None),
        };
        update_level(&mut self.level, &result);
        result
    }
}

fn hdr_write_result(status: i32, percent: u8) -> Result<Option<u8>, String> {
    if status == 0 {
        Ok(Some(percent))
    } else {
        Err(format!("HDR write failed ({status})"))
    }
}

fn ddc_write_result(ok: bool, error: u32, value: u32, max: u32) -> Result<Option<u8>, String> {
    if ok {
        Ok(Some(ddc_to_percent(value, max)))
    } else {
        Err(format!("DDC write failed ({error})"))
    }
}

fn update_level(level: &mut u8, result: &Result<Option<u8>, String>) {
    if let Ok(Some(applied)) = result {
        *level = *applied;
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Target::Ddc { handle, .. } = &self.target {
            // SAFETY: opened by `GetPhysicalMonitorsFromHMONITOR`, closed once.
            unsafe { DestroyPhysicalMonitor(handle.hPhysicalMonitor) };
        }
    }
}

fn header(kind: i32, size: usize, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size as u32,
        adapterId: adapter,
        id,
    }
}

/// An active connection from a desktop monitor to a display. Mirrored displays share a `gdi_name`.
pub struct ActivePath {
    gdi_name: [u16; 32],
    adapter: LUID,
    id: u32,
    /// PnP instance of the display, empty if unknown.
    pub instance: String,
    friendly_name: String,
    /// Connected like a laptop panel.
    internal: bool,
    /// SDR content brightness, if the display is in HDR mode.
    hdr_level: Option<u8>,
    /// HDR remains distinct from SDR even when reading the white level fails.
    hdr: bool,
}

pub fn active_paths() -> Vec<ActivePath> {
    let mut retries = 0;
    let paths = loop {
        let (mut path_count, mut mode_count) = (0, 0);
        // SAFETY: plain out-parameters.
        if unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        } != ERROR_SUCCESS
        {
            return Vec::new();
        }
        // SAFETY: both are plain-old-data for which zero is valid.
        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> =
            vec![unsafe { zeroed() }; path_count as usize];
        // SAFETY: as above.
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> =
            vec![unsafe { zeroed() }; mode_count as usize];
        // SAFETY: the counts are the buffers' lengths.
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                null_mut(),
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            retries += 1;
            if retries < 4 {
                continue;
            }
            return Vec::new();
        }
        if status != ERROR_SUCCESS {
            return Vec::new();
        }
        paths.truncate(path_count as usize);
        break paths;
    };

    paths
        .iter()
        .filter_map(|path| {
            // SAFETY: POD, filled in below.
            let mut source: DISPLAYCONFIG_SOURCE_DEVICE_NAME = unsafe { zeroed() };
            source.header = header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(),
                path.sourceInfo.adapterId,
                path.sourceInfo.id,
            );
            // SAFETY: the header's size matches its struct.
            if unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } != 0 {
                return None;
            }
            let (adapter, id) = (path.targetInfo.adapterId, path.targetInfo.id);
            let hdr = is_hdr(adapter, id);
            let (instance, friendly_name) = target_identity(adapter, id);
            Some(ActivePath {
                gdi_name: source.viewGdiDeviceName,
                adapter,
                id,
                instance,
                friendly_name,
                internal: matches!(
                    path.targetInfo.outputTechnology,
                    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
                ),
                hdr_level: hdr.then(|| hdr_level(adapter, id)).flatten(),
                hdr,
            })
        })
        .collect()
}

fn target_identity(adapter: LUID, id: u32) -> (String, String) {
    // SAFETY: POD, filled in below.
    let mut target: DISPLAYCONFIG_TARGET_DEVICE_NAME = unsafe { zeroed() };
    target.header = header(
        DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(),
        adapter,
        id,
    );
    // SAFETY: the header's size matches its struct.
    if unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } != 0 {
        return (String::new(), String::new());
    }
    let path = &target.monitorDevicePath;
    let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    let instance = backlight::instance_from_device_path(&String::from_utf16_lossy(&path[..len]));
    (instance, wide_text(&target.monitorFriendlyDeviceName))
}

fn wide_text(value: &[u16]) -> String {
    let len = value.iter().position(|&c| c == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..len])
}

/// The SDR content brightness of a display in HDR mode.
fn hdr_level(adapter: LUID, id: u32) -> Option<u8> {
    // SAFETY: POD, filled in below.
    let mut white: DISPLAYCONFIG_SDR_WHITE_LEVEL = unsafe { zeroed() };
    white.header = header(
        DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
        size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(),
        adapter,
        id,
    );
    // SAFETY: the header's size matches its struct.
    let ok = unsafe { DisplayConfigGetDeviceInfo(&mut white.header) == 0 };
    ok.then(|| sdr_white_to_percent(white.SDRWhiteLevel))
}

fn sdr_white_to_percent(white_level: u32) -> u8 {
    ((u64::from(white_level).saturating_sub(1000) + 25) / 50).min(100) as u8
}

fn ddc_to_percent(current: u32, max: u32) -> u8 {
    ((u64::from(current) * 100 + u64::from(max) / 2) / u64::from(max)).min(100) as u8
}

fn percent_to_ddc(percent: u8, max: u32) -> u32 {
    ((u64::from(percent) * u64::from(max) + 50) / 100) as u32
}

/// The percentages a DDC display with this maximum can hold: each requested percent rounded
/// to the value a write actually applies. Fine ranges yield every percent.
fn ddc_steps(max: u32) -> Vec<u8> {
    let mut steps: Vec<u8> = (0..=100)
        .map(|percent| ddc_to_percent(percent_to_ddc(percent, max), max))
        .collect();
    steps.dedup();
    steps
}

fn is_hdr(adapter: LUID, id: u32) -> bool {
    // SAFETY: POD, filled in below.
    let mut info: AdvancedColorInfo2 = unsafe { zeroed() };
    info.header = header(
        GET_ADVANCED_COLOR_INFO_2,
        size_of::<AdvancedColorInfo2>(),
        adapter,
        id,
    );
    // SAFETY: the header's size matches the struct.
    if unsafe { DisplayConfigGetDeviceInfo(&mut info.header) } == 0 {
        return info.active_color_mode == COLOR_MODE_HDR;
    }
    // Before 24H2 "advanced color enabled" (bit 1) meant HDR.
    // SAFETY: POD, filled in below.
    let mut old: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO = unsafe { zeroed() };
    old.header = header(
        DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
        size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(),
        adapter,
        id,
    );
    // SAFETY: as above; `value` is the plain-integer view of the flag union.
    unsafe { DisplayConfigGetDeviceInfo(&mut old.header) == 0 && old.Anonymous.value & 2 != 0 }
}

unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the `Vec` passed to `EnumDisplayMonitors` below.
    unsafe { (*(data as *mut Vec<HMONITOR>)).push(monitor) };
    1
}

/// Every monitor whose brightness can be driven, with its current level. Slow (DDC/CI reads take
/// tens of milliseconds), so call off the UI thread.
///
/// Built-in panels are left out if WMI takes longer than `panel_wait`; `on_late` is then called
/// once another `enumerate` would include them.
pub struct Enumeration {
    pub monitors: Vec<Monitor>,
    /// Internal display instances whose WMI scan has not completed yet.
    pub pending_panels: Vec<String>,
    pub panels_pending: bool,
    pub topology: Topology,
    pub unavailable: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Panel(usize),
    PendingPanel,
    Hdr(u8),
    UnreadableHdr,
    Ddc,
}

fn route(panel: Option<usize>, pending_internal: bool, hdr: bool, hdr_level: Option<u8>) -> Route {
    if let Some(index) = panel {
        Route::Panel(index)
    } else if pending_internal {
        Route::PendingPanel
    } else if hdr {
        hdr_level.map_or(Route::UnreadableHdr, Route::Hdr)
    } else {
        Route::Ddc
    }
}

type TopologyEntry = ([u16; 32], String, u32, i32, u32, bool, bool);
pub type Topology = Vec<TopologyEntry>;

fn signature(paths: &[ActivePath]) -> Topology {
    let mut entries: Topology = paths
        .iter()
        .map(|p| {
            (
                p.gdi_name,
                p.instance.clone(),
                p.adapter.LowPart,
                p.adapter.HighPart,
                p.id,
                p.internal,
                p.hdr,
            )
        })
        .collect();
    entries.sort();
    entries
}

pub fn topology() -> Topology {
    signature(&active_paths())
}

pub fn enumerate(panel_wait: Duration, on_late: fn()) -> Enumeration {
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback only runs during this call.
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect),
            &mut handles as *mut _ as LPARAM,
        )
    };
    let paths = active_paths();
    let topology = signature(&paths);
    // Keep internal-panel writes pending after a failed scan as well as a slow one. A later
    // refresh can retry the failed scan without losing the requested level.
    let (panels_pending, mut panels, scan_failed) = match backlight::panels(panel_wait, on_late) {
        None => (true, Vec::new(), false),
        Some(Ok(found)) => (false, found.panels, false),
        Some(Err(error)) => {
            diagnostic(
                &SCAN_FAILURES,
                &format!("WMI panel scan failed ({:?})", error.code()),
            );
            (true, Vec::new(), true)
        }
    };
    let mut out = Vec::new();
    let mut pending_panels = Vec::new();
    let mut unavailable = scan_failed && paths.iter().any(|p| p.internal);
    for monitor in handles {
        // SAFETY: POD, sized below.
        let mut info: MONITORINFOEXW = unsafe { zeroed() };
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `cbSize` says this is the extended struct.
        if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } == 0 {
            continue;
        }
        let mut handled = Vec::new();
        let shown: Vec<_> = paths
            .iter()
            .filter(|p| p.gdi_name == info.szDevice)
            .collect();
        for path in &shown {
            let panel = (!path.instance.is_empty())
                .then(|| panels.iter().position(|p| p.instance == path.instance))
                .flatten();
            match route(
                panel,
                panels_pending && path.internal,
                path.hdr,
                path.hdr_level,
            ) {
                Route::Panel(i) => {
                    let panel = panels.swap_remove(i);
                    out.push(Monitor {
                        level: panel.level,
                        target: Target::Backlight(panel),
                    });
                    handled.push(true);
                }
                Route::PendingPanel => {
                    // Its backlight may still turn up; do not move the SDR content brightness instead.
                    if !path.instance.is_empty() {
                        pending_panels.push(path.instance.clone());
                    }
                    handled.push(true);
                }
                Route::Hdr(level) => {
                    out.push(Monitor {
                        target: Target::Hdr {
                            adapter: path.adapter,
                            id: path.id,
                        },
                        level,
                    });
                    handled.push(true);
                }
                Route::UnreadableHdr => {
                    unavailable = true;
                    handled.push(true);
                }
                Route::Ddc => handled.push(false),
            }
        }
        // DDC/CI covers what is left, such as an external monitor mirroring a laptop panel
        // or an SDR monitor mirroring an HDR display.
        if shown.is_empty() || handled.contains(&false) {
            let mapping = if handled.iter().any(|&v| v) {
                Some(
                    shown
                        .iter()
                        .zip(&handled)
                        .map(|(p, &h)| (p.friendly_name.as_str(), h))
                        .collect::<Vec<_>>(),
                )
            } else {
                None
            };
            let (ddc, skipped) = ddc_monitors(monitor, mapping.as_deref());
            out.extend(ddc);
            unavailable |= skipped;
        }
    }
    Enumeration {
        monitors: out,
        pending_panels,
        panels_pending,
        topology,
        unavailable,
    }
}

fn ddc_monitors(monitor: HMONITOR, mapping: Option<&[(&str, bool)]>) -> (Vec<Monitor>, bool) {
    let mut count = 0;
    // SAFETY: plain out-parameter.
    if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count) } == 0 || count == 0 {
        return (Vec::new(), false);
    }
    // SAFETY: POD.
    let mut physical: Vec<PHYSICAL_MONITOR> = vec![unsafe { zeroed() }; count as usize];
    // SAFETY: `count` is the buffer's length.
    if unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, count, physical.as_mut_ptr()) } == 0 {
        return (Vec::new(), false);
    }
    let descriptions: Vec<_> = physical
        .iter()
        .map(|p| {
            let description = p.szPhysicalMonitorDescription;
            wide_text(&description)
        })
        .collect();
    let allowed = mapping.map(|paths| match_physical_targets(paths, &descriptions));
    let ambiguous = allowed
        .as_ref()
        .is_some_and(|v| v.iter().any(|x| x.is_none()));
    if ambiguous {
        diagnostic(
            &AMBIGUOUS_GROUPS,
            "ambiguous mirrored monitors; skipping unmatched DDC targets",
        );
    }
    let monitors = physical
        .into_iter()
        .enumerate()
        .filter_map(|(index, handle)| {
            if allowed.as_ref().is_some_and(|a| a[index] != Some(true)) {
                // SAFETY: opened above and not kept.
                unsafe { DestroyPhysicalMonitor(handle.hPhysicalMonitor) };
                return None;
            }
            let (mut current, mut max) = (0, 0);
            // DDC/CI replies are flaky; one retry covers the usual transient failure.
            let ok = (0..2).any(|_| {
                // SAFETY: live handle, plain out-parameters.
                unsafe {
                    GetVCPFeatureAndVCPFeatureReply(
                        handle.hPhysicalMonitor,
                        VCP_BRIGHTNESS,
                        null_mut(),
                        &mut current,
                        &mut max,
                    ) != 0
                }
            });
            if !ok || max == 0 {
                // SAFETY: opened above and not kept.
                unsafe { DestroyPhysicalMonitor(handle.hPhysicalMonitor) };
                return None;
            }
            Some(Monitor {
                level: ddc_to_percent(current, max),
                target: Target::Ddc { handle, max },
            })
        })
        .collect();
    (monitors, ambiguous)
}

/// A mixed clone group must be identified unambiguously before DDC can be used.
/// `handled` means that HDR or WMI already owns the corresponding target.
fn match_physical_targets(paths: &[(&str, bool)], descriptions: &[String]) -> Vec<Option<bool>> {
    descriptions
        .iter()
        .map(|description| {
            if description.is_empty()
                || descriptions
                    .iter()
                    .filter(|d| d.eq_ignore_ascii_case(description))
                    .count()
                    != 1
            {
                return None;
            }
            let mut matches = paths
                .iter()
                .filter(|(name, _)| !name.is_empty() && name.eq_ignore_ascii_case(description));
            let (_, handled) = matches.next()?;
            if matches.next().is_some() {
                None
            } else {
                Some(!handled)
            }
        })
        .collect()
}

fn diagnostic(counter: &AtomicUsize, message: &str) {
    use windows_sys::Win32::System::Diagnostics::Debug::OutputDebugStringW;
    let count = counter.fetch_add(1, Ordering::Relaxed).saturating_add(1);
    if !count.is_power_of_two() {
        return;
    }
    let text: Vec<u16> = format!("rustyslide: {message} (occurrence {count})\0")
        .encode_utf16()
        .collect();
    // SAFETY: the string is NUL-terminated and lives through the call.
    unsafe { OutputDebugStringW(text.as_ptr()) };
}

/// A monitor for tests that must not touch real hardware.
#[cfg(test)]
pub(crate) fn fake_monitor(level: u8) -> Monitor {
    Monitor {
        target: Target::Hdr {
            adapter: LUID {
                LowPart: 0,
                HighPart: 0,
            },
            id: 0,
        },
        level,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdr_white_level_rounds_to_nearest_percent() {
        assert_eq!(sdr_white_to_percent(0), 0);
        assert_eq!(sdr_white_to_percent(1000), 0);
        assert_eq!(sdr_white_to_percent(1024), 0);
        assert_eq!(sdr_white_to_percent(1025), 1);
        assert_eq!(sdr_white_to_percent(1049), 1);
        assert_eq!(sdr_white_to_percent(3500), 50);
        assert_eq!(sdr_white_to_percent(6000), 100);
        assert_eq!(sdr_white_to_percent(u32::MAX), 100);
    }

    #[test]
    fn ddc_conversions_avoid_u32_overflow() {
        assert_eq!(ddc_to_percent(50, 100), 50);
        assert_eq!(ddc_to_percent(u32::MAX, u32::MAX), 100);
        assert_eq!(ddc_to_percent(u32::MAX / 2, u32::MAX), 50);
        assert_eq!(percent_to_ddc(100, u32::MAX), u32::MAX);
        assert_eq!(percent_to_ddc(50, 100), 50);
    }

    #[test]
    fn ddc_steps_are_the_percents_a_write_can_hold() {
        assert_eq!(ddc_steps(100), (0..=100).collect::<Vec<u8>>());
        assert_eq!(
            ddc_steps(10),
            vec![0u8, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100]
        );
        assert_eq!(ddc_steps(u32::MAX), (0..=100).collect::<Vec<u8>>());
    }

    #[test]
    fn failed_and_pending_writes_do_not_change_cached_level() {
        let mut level = 70;
        update_level(&mut level, &hdr_write_result(5, 40));
        update_level(&mut level, &ddc_write_result(false, 5, 4, 10));
        update_level(&mut level, &Ok(None));
        assert_eq!(level, 70);
        update_level(&mut level, &ddc_write_result(true, 0, 4, 10));
        assert_eq!(level, 40);
        update_level(&mut level, &hdr_write_result(0, 60));
        assert_eq!(level, 60);
    }

    #[test]
    fn mirrored_targets_never_duplicate_hdr_or_panel_writes() {
        let paths = [("Laptop panel", true), ("External display", false)];
        let descriptions = vec!["External display".into(), "Laptop panel".into()];
        assert_eq!(
            match_physical_targets(&paths, &descriptions),
            vec![Some(true), Some(false)]
        );
    }

    #[test]
    fn ambiguous_mirrored_targets_are_not_written() {
        let paths = [("Same display", true), ("Same display", false)];
        let descriptions = vec!["Same display".into(), "Same display".into()];
        assert_eq!(
            match_physical_targets(&paths, &descriptions),
            vec![None, None]
        );
        assert_eq!(
            match_physical_targets(&[("HDR", true), ("SDR", false)], &["Unknown".into()]),
            vec![None]
        );
    }

    #[test]
    fn topology_detects_hdr_and_connection_changes() {
        let mut path = ActivePath {
            gdi_name: [0; 32],
            adapter: LUID {
                LowPart: 1,
                HighPart: 2,
            },
            id: 3,
            instance: "panel".into(),
            friendly_name: String::new(),
            internal: true,
            hdr_level: None,
            hdr: false,
        };
        let sdr = signature(std::slice::from_ref(&path));
        path.hdr = true;
        assert_ne!(sdr, signature(std::slice::from_ref(&path)));
        assert_ne!(sdr, signature(&[]));
    }

    #[test]
    fn unreadable_hdr_never_falls_through_to_ddc() {
        assert_eq!(route(None, false, true, None), Route::UnreadableHdr);
        assert_eq!(route(None, false, true, Some(40)), Route::Hdr(40));
        assert_eq!(route(None, false, false, None), Route::Ddc);
        assert_eq!(route(Some(2), false, true, None), Route::Panel(2));
        assert_eq!(route(None, true, true, None), Route::PendingPanel);
    }
}
