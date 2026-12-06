//! Aplicação em foco: só o nome do executável, nunca o título da janela.

use windows_sys::Win32::Foundation::{CloseHandle, HWND};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

pub const NO_APP: &str = "(nenhuma)";
pub const UNKNOWN_APP: &str = "(desconhecida)";

pub fn pid_of(hwnd: HWND) -> u32 {
    if hwnd.is_null() {
        return 0;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

pub fn foreground_pid() -> u32 {
    pid_of(unsafe { GetForegroundWindow() })
}

/// Nome do executável em minúsculas (ex.: "code.exe").
pub fn exe_name(pid: u32) -> String {
    if pid == 0 {
        return NO_APP.to_string();
    }
    unsafe {
        // PROCESS_QUERY_LIMITED_INFORMATION também funciona para processos elevados.
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return UNKNOWN_APP.to_string();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return UNKNOWN_APP.to_string();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\').next().unwrap_or(&path).to_lowercase()
    }
}
