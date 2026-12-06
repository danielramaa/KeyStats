//! Monitores ligados agora: contornos para o heatmap do rato e tamanho físico do píxel
//! (para converter a distância do rato em metros).

use std::ptr;

use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateDCW, DeleteDC, EnumDisplayMonitors, GetDeviceCaps, GetMonitorInfoW, HDC, HMONITOR,
    HORZRES, HORZSIZE, MONITORINFO,
};
use windows_sys::core::BOOL;

use crate::win::wide;

const MONITORINFOF_PRIMARY: u32 = 1;
/// Píxel de 96 DPI, se o Windows não souber o tamanho físico do ecrã.
const FALLBACK_MM_PER_PX: f64 = 25.4 / 96.0;

#[derive(Clone, Copy)]
pub struct Monitor {
    /// Em píxeis físicos, no ecrã virtual (pode ter coordenadas negativas).
    pub rect: RECT,
    pub primary: bool,
}

/// Monitores pela ordem do Windows, com o principal primeiro.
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

/// Milímetros por píxel do monitor principal, a partir do tamanho físico que o monitor
/// declara (EDID). A distância do rato só é guardada em píxeis, por isso a conversão usa
/// sempre o principal.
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
        // Valores absurdos (0, projetores, monitores que não declaram o tamanho).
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
        // O principal começa sempre em (0, 0).
        assert_eq!((r.left, r.top), (0, 0));
        assert!((0.08..=0.8).contains(&mm_per_px()));
    }
}
