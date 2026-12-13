//! Global keyboard and mouse hooks (`WH_KEYBOARD_LL` / `WH_MOUSE_LL`).
//!
//! The callbacks do no work at all: they read the fields, send an `Event` on the channel and
//! return immediately. If they take longer than `LowLevelHooksTimeout`, Windows removes the hook
//! without warning.

use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RMENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EVENT_SYSTEM_FOREGROUND, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, LLKHF_INJECTED, WINEVENT_OUTOFCONTEXT,
    LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT,
    WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_XBUTTONDOWN, XBUTTON1,
};

use crate::aggregator::{Button, Event, Msg, mods};
use crate::foreground;

/// The callbacks receive no context, so the channel and the options live in statics.
static SENDER: OnceLock<Sender<Msg>> = OnceLock::new();
static COUNT_INJECTED: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);

/// Installs the hooks and runs the message loop until `stop()`. Blocks the calling thread.
pub fn run(tx: Sender<Msg>, count_injected: bool) -> Result<(), String> {
    COUNT_INJECTED.store(count_injected, Ordering::Relaxed);
    SENDER
        .set(tx)
        .map_err(|_| "the hooks are already installed".to_string())?;

    unsafe {
        // Creates the thread's message queue before publishing the id, so the
        // PostThreadMessageW from stop() is not lost.
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
        THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);

        let hmod = GetModuleHandleW(ptr::null());
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0);
        if kb.is_null() {
            return Err(format!("SetWindowsHookExW(keyboard) failed: {}", GetLastError()));
        }
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);
        if mouse.is_null() {
            let err = GetLastError();
            UnhookWindowsHookEx(kb);
            return Err(format!("SetWindowsHookExW(mouse) failed: {err}"));
        }
        // Changes of the focused window. If this fails, every app is recorded as "unknown",
        // but collection continues.
        let fg = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            ptr::null_mut(),
            Some(foreground_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        send(Event::Foreground { pid: foreground::foreground_pid() });

        // The hooks are called while this thread waits in GetMessageW.
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {}

        if !fg.is_null() {
            UnhookWinEvent(fg);
        }
        UnhookWindowsHookEx(mouse);
        UnhookWindowsHookEx(kb);
    }
    Ok(())
}

/// Asks the hooks thread to leave the loop. Can be called from any thread.
pub fn stop() {
    let id = THREAD_ID.load(Ordering::SeqCst);
    if id != 0 {
        unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
    }
}

/// Also count software-generated input (options window). Applies immediately.
pub fn set_count_injected(on: bool) {
    COUNT_INJECTED.store(on, Ordering::Relaxed);
}

pub fn count_injected() -> bool {
    COUNT_INJECTED.load(Ordering::Relaxed)
}

/// While paused the hooks stay installed, but send no keys or mouse events.
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
    // The paused time must not count as active time when resuming.
    if let Some(tx) = SENDER.get() {
        let _ = tx.send(Msg::ResetIdle);
    }
}

pub fn is_paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

fn send(ev: Event) {
    if let Some(tx) = SENDER.get() {
        let _ = tx.send(Msg::Input(ev));
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && !is_paused() {
        let k = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let injected = k.flags & LLKHF_INJECTED != 0;
        // AltGr generates a fake LCtrl with scan code 0x21D; it is not a real key.
        let fake_ctrl = k.scanCode & 0x200 != 0;

        let is_down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);

        if is_down && !fake_ctrl && (!injected || COUNT_INJECTED.load(Ordering::Relaxed)) {
            let ext = if k.flags & LLKHF_EXTENDED != 0 { 0x100 } else { 0 };
            let key = (k.scanCode & 0xFF) as u16 | ext;
            let vk = k.vkCode as u16;
            // Inside an LL hook the async state of the current key has not been updated
            // yet: if it is already down, this is auto-repeat. Unlike tracking key-ups by
            // hand, this does not get stuck when a key-up is lost (Win+L, UIPI).
            let repeat = is_held(vk);
            send(Event::KeyDown { key, vk, repeat, mods: modifiers() });
        }
    }
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

/// The executable name is resolved in the aggregator; here only the PID is read.
unsafe extern "system" fn foreground_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    send(Event::Foreground { pid: foreground::pid_of(hwnd) });
}

fn is_held(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

fn modifiers() -> u8 {
    let mut m = 0;
    if is_held(VK_CONTROL) {
        m |= mods::CTRL;
    }
    if is_held(VK_SHIFT) {
        m |= mods::SHIFT;
    }
    if is_held(VK_MENU) {
        m |= mods::ALT;
    }
    if is_held(VK_LWIN) || is_held(VK_RWIN) {
        m |= mods::WIN;
    }
    if is_held(VK_RMENU) {
        m |= mods::ALTGR;
    }
    m
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && !is_paused() {
        let m = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let injected = m.flags & LLMHF_INJECTED != 0;

        if !injected || COUNT_INJECTED.load(Ordering::Relaxed) {
            // pt is always in physical coordinates (per-monitor aware).
            let (x, y) = (m.pt.x, m.pt.y);
            let hi = (m.mouseData >> 16) as u16;
            let ev = match wparam as u32 {
                WM_MOUSEMOVE => Some(Event::MouseMove { x, y }),
                WM_LBUTTONDOWN => Some(Event::MouseDown { button: Button::Left, x, y }),
                WM_RBUTTONDOWN => Some(Event::MouseDown { button: Button::Right, x, y }),
                WM_MBUTTONDOWN => Some(Event::MouseDown { button: Button::Middle, x, y }),
                WM_XBUTTONDOWN => {
                    let button = if hi == XBUTTON1 { Button::X1 } else { Button::X2 };
                    Some(Event::MouseDown { button, x, y })
                }
                WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Some(Event::Wheel { delta: hi as i16 }),
                _ => None,
            };
            if let Some(ev) = ev {
                send(ev);
            }
        }
    }
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}
