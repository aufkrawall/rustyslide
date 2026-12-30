//! Per-monitor brightness. SDR mode drives the panel over DDC/CI; HDR mode drives Windows'
//! "SDR content brightness" (SDR white level), since monitors usually lock DDC there. Built-in
//! laptop panels have a backlight control of their own that works in both modes.

#[path = "backlight.rs"]
pub mod backlight;

use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Devices::Display::*;
use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LPARAM, LUID, RECT,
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

    pub fn set(&mut self, percent: u8) {
        let percent = percent.min(100);
        match &self.target {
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
                unsafe { DisplayConfigSetDeviceInfo(&request.header) };
            }
            Target::Ddc { handle, max } => {
                let value = percent_to_ddc(percent, *max);
                // SAFETY: the handle stays open until `Drop`.
                unsafe { SetVCPFeature(handle.hPhysicalMonitor, VCP_BRIGHTNESS, value) };
            }
            Target::Backlight(panel) => panel.set(percent),
        }
        self.level = percent;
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
    /// Connected like a laptop panel.
    internal: bool,
    /// SDR content brightness, if the display is in HDR mode.
    hdr_level: Option<u8>,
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
            Some(ActivePath {
                gdi_name: source.viewGdiDeviceName,
                adapter,
                id,
                instance: instance(adapter, id),
                internal: matches!(
                    path.targetInfo.outputTechnology,
                    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                        | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
                ),
                hdr_level: hdr_level(adapter, id),
            })
        })
        .collect()
}

fn instance(adapter: LUID, id: u32) -> String {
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
        return String::new();
    }
    let path = &target.monitorDevicePath;
    let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
    backlight::instance_from_device_path(&String::from_utf16_lossy(&path[..len]))
}

/// The SDR content brightness of a display in HDR mode.
fn hdr_level(adapter: LUID, id: u32) -> Option<u8> {
    if !is_hdr(adapter, id) {
        return None;
    }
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
pub fn enumerate(panel_wait: Duration, on_late: fn()) -> Vec<Monitor> {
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
    // An error leaves the external monitors usable; the probe example prints it.
    let scan = backlight::panels(panel_wait, on_late);
    let panels_pending = scan.is_none();
    let mut panels = scan
        .and_then(Result::ok)
        .map_or_else(Vec::new, |found| found.panels);
    let mut out = Vec::new();
    for monitor in handles {
        // SAFETY: POD, sized below.
        let mut info: MONITORINFOEXW = unsafe { zeroed() };
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `cbSize` says this is the extended struct.
        if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } == 0 {
            continue;
        }
        let mut handled = 0;
        let shown: Vec<_> = paths
            .iter()
            .filter(|p| p.gdi_name == info.szDevice)
            .collect();
        for path in &shown {
            if !path.instance.is_empty()
                && let Some(i) = panels.iter().position(|p| p.instance == path.instance)
            {
                let panel = panels.swap_remove(i);
                out.push(Monitor {
                    level: panel.level,
                    target: Target::Backlight(panel),
                });
                handled += 1;
            } else if panels_pending && path.internal {
                // Its backlight may still turn up; do not move the SDR content brightness instead.
                handled += 1;
            } else if let Some(level) = path.hdr_level {
                out.push(Monitor {
                    target: Target::Hdr {
                        adapter: path.adapter,
                        id: path.id,
                    },
                    level,
                });
                handled += 1;
            }
        }
        // DDC/CI covers what is left, such as an external monitor mirroring a laptop panel
        // or an SDR monitor mirroring an HDR display.
        if shown.is_empty() || handled < shown.len() {
            out.extend(ddc_monitors(monitor));
        }
    }
    out
}

fn ddc_monitors(monitor: HMONITOR) -> Vec<Monitor> {
    let mut count = 0;
    // SAFETY: plain out-parameter.
    if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count) } == 0 || count == 0 {
        return Vec::new();
    }
    // SAFETY: POD.
    let mut physical: Vec<PHYSICAL_MONITOR> = vec![unsafe { zeroed() }; count as usize];
    // SAFETY: `count` is the buffer's length.
    if unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, count, physical.as_mut_ptr()) } == 0 {
        return Vec::new();
    }
    physical
        .into_iter()
        .filter_map(|handle| {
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
        .collect()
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
}
