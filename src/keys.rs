//! Key utilities: VK → scan code conversion, names and classification.
//!
//! A key is identified by `key = scan code (8 bits) | 0x100 if "extended"`.
//! It is the physical position, so it does not depend on the active layout.

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyNameTextW, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW,
};

pub const VK_BACK: u16 = 0x08;
pub const VK_SPACE: u16 = 0x20;

/// Scan code of a VK, for injected events that arrive without a scan code.
pub fn key_from_vk(vk: u16) -> u16 {
    let sc = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC_EX) };
    let ext = if sc & 0xFF00 == 0xE000 { 0x100 } else { 0 };
    (sc & 0xFF) as u16 | ext
}

/// Key name according to the active layout (e.g. "SPACE", "RIGHT CTRL").
pub fn key_name(key: u16) -> String {
    let lparam = ((key as i32 & 0xFF) << 16) | ((key as i32 & 0x100) << 16);
    let mut buf = [0u16; 64];
    let len = unsafe { GetKeyNameTextW(lparam, buf.as_mut_ptr(), buf.len() as i32) };
    if len > 0 {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        format!("0x{key:03X}")
    }
}

/// Short label for shortcuts: "C", "5", "F4", otherwise the layout name.
pub fn label(vk: u16, key: u16) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => key_name(key),
    }
}

pub fn is_modifier(vk: u16) -> bool {
    // Shift, Ctrl, Alt (generic and L/R) and the Windows keys.
    matches!(vk, 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

/// Keys that produce a character when typing (for WPM).
pub fn is_char(vk: u16) -> bool {
    matches!(
        vk,
        VK_SPACE
            | 0x30..=0x39 // digits
            | 0x41..=0x5A // letters
            | 0x60..=0x6F // numeric keypad
            | 0xBA..=0xC0 // OEM 1–3 (includes , . - +)
            | 0xDB..=0xDF // OEM 4–8 (includes º ´ ~ ' «)
            | 0xE2 // OEM 102 (< > on the ISO keyboard)
    )
}
