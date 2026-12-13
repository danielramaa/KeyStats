//! Currently connected monitors: outlines for the mouse heatmap and the physical pixel size
//! (to convert the mouse distance to metres).

use std::ptr;

use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateDCW, DeleteDC, EnumDisplayMonitors, GetDeviceCaps, GetMonitorInfoW, HDC, HMONITOR,
    HORZRES, HORZSIZE, MONITORINFO,
};
use windows_sys::core::BOOL;

use crate::win::wide;

const MONITORINFOF_PRIMARY: u32 = 1;
/// 96 DPI pixel, if Windows does not know the physical size of the screen.
const FALLBACK_MM_PER_PX: f64 = 25.4 / 96.0;

#[derive(Clone, Copy)]
pub struct Monitor {
    /// In physical pixels, on the virtual screen (may have negative coordinates).
    pub rect: RECT,
    pub primary: bool,
}

/// Monitors in Windows' order, with the primary first.
pub fn list() -> Vec<Monitor> {
    unsafe extern "system" fn callback(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let monitors = unsafe { &mut *(data as *mut Vec<Monitor>) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            monitors.push(Monitor { rect: info.rcMonitor, primary: info.dwFlags & MONITORINFOF_PRIMARY != 0 });
        }
        1
    }

    let mut monitors: Vec<Monitor> = Vec::new();
    unsafe {
        EnumDisplayMonitors(ptr::null_mut(), ptr::null(), Some(callback), &mut monitors as *mut _ as LPARAM)
    };
    monitors.sort_by_key(|m| !m.primary);
    monitors
}

/// Millimetres per pixel of the primary monitor, from the physical size the monitor
/// reports (EDID). The mouse distance is only stored in pixels, so the conversion always
/// uses the primary.
pub fn mm_per_px() -> f64 {
    let display = wide("DISPLAY");
    unsafe {
        let hdc = CreateDCW(display.as_ptr(), ptr::null(), ptr::null(), ptr::null());
        if hdc.is_null() {
            return FALLBACK_MM_PER_PX;
        }
        let (mm, px) = (GetDeviceCaps(hdc, HORZSIZE as i32), GetDeviceCaps(hdc, HORZRES as i32));
        DeleteDC(hdc);
        let value = mm as f64 / px.max(1) as f64;
        // Absurd values (0, projectors, monitors that do not report their size).
        if (0.08..=0.8).contains(&value) { value } else { FALLBACK_MM_PER_PX }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_monitors() {
        let monitors = list();
        assert!(!monitors.is_empty());
        assert!(monitors[0].primary);
        let r = monitors[0].rect;
        // The primary always starts at (0, 0).
        assert_eq!((r.left, r.top), (0, 0));
        assert!((0.08..=0.8).contains(&mm_per_px()));
    }
}
