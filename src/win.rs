//! Small Win32 utilities.

use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW,
};

/// Zero-terminated UTF-16 string, to pass to the API.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn message_box(text: &str, error: bool) {
    let text = wide(text);
    let caption = wide("KeyStats");
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), caption.as_ptr(), MB_OK | icon) };
}

/// Creates the named single-instance mutex. Returns `true` if another instance already existed.
/// The handle stays open until the process exits.
pub fn already_running(name: &str) -> bool {
    let name = wide(name);
    unsafe {
        let handle = CreateMutexW(ptr::null(), 0, name.as_ptr());
        !handle.is_null() && GetLastError() == ERROR_ALREADY_EXISTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_instance_is_detected() {
        let name = format!("Local\\KeyStats-test-{}", std::process::id());
        assert!(!already_running(&name));
        assert!(already_running(&name));
    }
}
