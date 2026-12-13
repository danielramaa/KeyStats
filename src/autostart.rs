//! Start with Windows: a value in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};

use crate::win::wide;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "KeyStats";

pub fn is_enabled(name: &str) -> bool {
    let (key, name) = (wide(RUN_KEY), wide(name));
    let mut size = 0u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut size,
        )
    };
    r == ERROR_SUCCESS
}

/// Registers `exe` to start at login. Returns the Win32 error code on failure.
pub fn enable(name: &str, exe: &Path) -> Result<(), u32> {
    let (key, name) = (wide(RUN_KEY), wide(name));
    let data = wide(&format!("\"{}\"", exe.display()));
    let r = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    };
    if r == ERROR_SUCCESS { Ok(()) } else { Err(r) }
}

/// Turns starting with Windows on or off for the running `.exe`.
pub fn set(on: bool) -> Result<(), String> {
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        enable(VALUE_NAME, &exe).map_err(|code| format!("error {code}"))
    } else {
        disable(VALUE_NAME).map_err(|code| format!("error {code}"))
    }
}

pub fn disable(name: &str) -> Result<(), u32> {
    let (key, name) = (wide(RUN_KEY), wide(name));
    let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
    if r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(r) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Touches the registry (with a test name, deleted at the end): runs only with
    /// `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn enable_then_disable() {
        let name = "KeyStats-test";
        let exe = Path::new(r"C:\test\path\keystats.exe");
        disable(name).unwrap();
        assert!(!is_enabled(name));
        enable(name, exe).unwrap();
        assert!(is_enabled(name));
        disable(name).unwrap();
        assert!(!is_enabled(name));
        // Deleting what no longer exists is not an error.
        disable(name).unwrap();
    }
}
