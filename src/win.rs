//! The few Win32 calls Rune does not cover.

use std::mem::{size_of, transmute};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

use rune::raw_window_handle::{RawWindowHandle, WindowHandle};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, FreeLibrary, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForSystem,
    GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetCursorPos, GetWindowLongW, PostMessageW, SC_MONITORPOWER, SM_CXSMICON,
    SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetWindowLongW, SetWindowPos, WM_DEVICECHANGE, WM_DISPLAYCHANGE, WM_NCDESTROY,
    WM_SETTINGCHANGE, WM_SYSCOMMAND, WS_SYSMENU,
};
use windows_sys::w;

/// The popup's window handle, 0 until it has been created.
static POPUP: AtomicIsize = AtomicIsize::new(0);
#[cfg(test)]
static DISPLAY_EVENTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A concise debugger-visible diagnostic; callers must not include device identifiers.
pub fn diagnostic(message: &str) {
    use windows_sys::Win32::System::Diagnostics::Debug::OutputDebugStringW;
    let text: Vec<u16> = format!("rustyslide: {message}\0").encode_utf16().collect();
    // SAFETY: the string is NUL-terminated and lives through the call.
    unsafe { OutputDebugStringW(text.as_ptr()) };
}

pub fn open_startup_settings() -> bool {
    // SAFETY: all string arguments are static NUL-terminated strings; no pointers are retained.
    unsafe {
        ShellExecuteW(
            null_mut(),
            w!("open"),
            w!("ms-settings:startupapps"),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32
    }
}

fn is_display_event(message: u32) -> bool {
    matches!(
        message,
        WM_DISPLAYCHANGE | WM_DEVICECHANGE | WM_SETTINGCHANGE
    )
}

fn dispatch_display_event(message: u32, on_change: impl FnOnce(bool)) {
    if is_display_event(message) {
        on_change(message != WM_SETTINGCHANGE);
    }
}

unsafe extern "system" fn display_subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    #[cfg(test)]
    if is_display_event(message) {
        DISPLAY_EVENTS.fetch_add(1, Ordering::SeqCst);
    }
    dispatch_display_event(message, crate::display_changed);
    if message == WM_NCDESTROY {
        // SAFETY: this callback is installed on this window on its owning thread.
        unsafe { RemoveWindowSubclass(hwnd, Some(display_subclass), id) };
    }
    // SAFETY: forwarding the message to the next window procedure is required by the subclass API.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

fn install_display_notifications(hwnd: HWND) -> bool {
    // SAFETY: the caller owns this live window on the current thread; no external data is held.
    unsafe { SetWindowSubclass(hwnd, Some(display_subclass), 1, 0) != 0 }
}

pub fn set_dpi_aware() {
    // SAFETY: a documented constant; failing (already set) is harmless.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// False when another copy already runs. The mutex is left to process exit to release.
pub fn claim_single_instance() -> bool {
    // SAFETY: a constant NUL-terminated name; the last error is read right after.
    unsafe {
        let handle = CreateMutexW(null(), 0, w!("Local\\rustyslide-single-instance"));
        !handle.is_null() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Lets native context menus follow the light/dark app setting. Windows only exposes this through
/// `uxtheme.dll` ordinals (135 `SetPreferredAppMode`, 136 `FlushMenuThemes`).
pub fn follow_theme_in_menus() {
    // SAFETY: system DLL by constant name; the ordinals have had these signatures since 1903.
    unsafe {
        let uxtheme = LoadLibraryExW(w!("uxtheme.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if uxtheme.is_null() {
            return;
        }
        if let Some(set_mode) = GetProcAddress(uxtheme, 135 as *const u8) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = transmute(set_mode);
            set_mode(1); // AllowDark
        }
        if let Some(flush) = GetProcAddress(uxtheme, 136 as *const u8) {
            let flush: unsafe extern "system" fn() = transmute(flush);
            flush();
        }
        FreeLibrary(uxtheme);
    }
}

/// The taskbar's theme, which is a separate setting from the app theme.
pub fn taskbar_is_dark() -> bool {
    let (mut value, mut size) = (0u32, size_of::<u32>() as u32);
    // SAFETY: `size` is the size of `value`.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    status != 0 || value == 0
}

pub fn tray_icon_size() -> u32 {
    // SAFETY: plain value queries.
    unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) }.max(16) as u32
}

/// Physical top-left for a popup of `size` logical points: just above the taskbar on the monitor
/// under the cursor, centred on the cursor (which is on the tray icon) as far as the screen allows.
pub fn popup_position(size: (f32, f32)) -> (i32, i32) {
    const GAP: f32 = 12.0;
    let mut cursor = POINT { x: 0, y: 0 };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: plain out-parameters.
    let has_monitor = unsafe {
        GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let ok = GetMonitorInfoW(monitor, &mut info) != 0;
        if ok {
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        }
        ok
    };
    let scale = dpi as f32 / 96.0;
    let px = |v: f32| (v * scale).round() as i32;
    let (width, height, gap) = (px(size.0), px(size.1), px(GAP));
    if !has_monitor {
        return (
            (cursor.x - width / 2).max(0),
            (cursor.y - height - gap).max(0),
        );
    }
    let work = info.rcWork;
    let x = (cursor.x - width / 2)
        .min(work.right - width - gap)
        .max(work.left + gap);
    (x, work.bottom - height - gap)
}

/// Rounds the popup's corners and takes away its system menu. Rune's borderless windows keep the
/// native caption styles, and with `WS_SYSMENU` Windows now and then paints a red close button into
/// the popup as it opens. Rune leaves the style alone when it only shows or hides the window.
pub fn style_popup(window: WindowHandle<'_>) {
    let RawWindowHandle::Win32(handle) = window.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as HWND;
    let preference = DWMWCP_ROUND;
    POPUP.store(hwnd as isize, Ordering::Relaxed);
    if !install_display_notifications(hwnd) {
        diagnostic("could not subscribe to display changes");
    }
    // SAFETY: a live window handle and an attribute of the stated size.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        SetWindowLongW(hwnd, GWL_STYLE, style & !(WS_SYSMENU as i32));
        let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0, flags);
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const preference).cast(),
            size_of_val(&preference) as u32,
        )
    };
}

/// Puts all displays into power saving, like Windows' idle timeout. Any input wakes them.
pub fn turn_off_displays() {
    let popup = POPUP.load(Ordering::Relaxed);
    if popup == 0 {
        return;
    }
    std::thread::spawn(move || {
        // The hand still resting on the mouse after the click would wake the screen at once.
        std::thread::sleep(Duration::from_millis(500));
        // SAFETY: posting to a handle is safe even if the window is gone. 2 means "off".
        unsafe { PostMessageW(popup as HWND, WM_SYSCOMMAND, SC_MONITORPOWER as usize, 2) };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_notifications_request_a_refresh() {
        for message in [WM_DISPLAYCHANGE, WM_DEVICECHANGE, WM_SETTINGCHANGE] {
            let mut force = None;
            dispatch_display_event(message, |value| force = Some(value));
            assert_eq!(force, Some(message != WM_SETTINGCHANGE));
        }
        let mut called = false;
        dispatch_display_event(WM_SYSCOMMAND, |_| called = true);
        assert!(!called);
    }

    #[test]
    fn hidden_window_receives_display_notifications() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, WS_POPUP,
        };
        DISPLAY_EVENTS.store(0, Ordering::SeqCst);
        // SAFETY: a hidden window using a built-in class, created and destroyed on this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!hwnd.is_null());
        assert!(install_display_notifications(hwnd));
        let before = DISPLAY_EVENTS.load(Ordering::SeqCst);
        // SAFETY: the window is live on this thread; this message has no pointer parameters.
        unsafe { SendMessageW(hwnd, WM_DISPLAYCHANGE, 32, 0) };
        assert!(DISPLAY_EVENTS.load(Ordering::SeqCst) > before);
        // SAFETY: the test created this window and no longer uses it.
        assert_ne!(unsafe { DestroyWindow(hwnd) }, 0);
    }
}
