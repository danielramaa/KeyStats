//! Hooks globais de teclado e rato (`WH_KEYBOARD_LL` / `WH_MOUSE_LL`).
//!
//! Os callbacks não fazem trabalho nenhum: leem os campos, enviam um `Event` pelo canal e
//! devolvem logo. Se demorarem mais do que o `LowLevelHooksTimeout`, o Windows retira o hook
//! sem avisar.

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

/// Os callbacks não recebem contexto, por isso o canal e as opções vivem em estáticos.
static SENDER: OnceLock<Sender<Msg>> = OnceLock::new();
static COUNT_INJECTED: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);

/// Instala os hooks e corre o loop de mensagens até `stop()`. Bloqueia a thread que o chama.
pub fn run(tx: Sender<Msg>, count_injected: bool) -> Result<(), String> {
    COUNT_INJECTED.store(count_injected, Ordering::Relaxed);
    SENDER
        .set(tx)
        .map_err(|_| "os hooks já estão instalados".to_string())?;

    unsafe {
        // Cria a fila de mensagens da thread antes de publicar o id, para o
        // PostThreadMessageW de stop() não se perder.
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
        THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);

        let hmod = GetModuleHandleW(ptr::null());
        let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0);
        if kb.is_null() {
            return Err(format!("SetWindowsHookExW(teclado) falhou: {}", GetLastError()));
        }
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);
        if mouse.is_null() {
            let err = GetLastError();
            UnhookWindowsHookEx(kb);
            return Err(format!("SetWindowsHookExW(rato) falhou: {err}"));
        }
        // Mudanças da janela em foco. Se falhar, as apps ficam todas como "desconhecida",
        // mas a recolha continua.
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

        // Os hooks são chamados enquanto esta thread espera em GetMessageW.
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {}

        if !fg.is_null() {
            UnhookWinEvent(fg);
        }
        UnhookWindowsHookEx(mouse);
        UnhookWindowsHookEx(kb);
    }
    Ok(())
}

/// Pede à thread dos hooks para sair do loop. Pode ser chamado de qualquer thread.
pub fn stop() {
    let id = THREAD_ID.load(Ordering::SeqCst);
    if id != 0 {
        unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
    }
}

/// Contar também input gerado por software (janela de opções). Aplica-se logo.
pub fn set_count_injected(on: bool) {
    COUNT_INJECTED.store(on, Ordering::Relaxed);
}

pub fn count_injected() -> bool {
    COUNT_INJECTED.load(Ordering::Relaxed)
}

/// Em pausa os hooks continuam instalados, mas não enviam teclas nem rato.
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
    // O tempo parado não pode contar como tempo ativo ao retomar.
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
        // O AltGr gera um LCtrl falso com scan code 0x21D; não é uma tecla real.
        let fake_ctrl = k.scanCode & 0x200 != 0;

        let is_down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);

        if is_down && !fake_ctrl && (!injected || COUNT_INJECTED.load(Ordering::Relaxed)) {
            let ext = if k.flags & LLKHF_EXTENDED != 0 { 0x100 } else { 0 };
            let key = (k.scanCode & 0xFF) as u16 | ext;
            let vk = k.vkCode as u16;
            // Dentro de um hook LL o estado assíncrono da tecla atual ainda não foi
            // atualizado: se já está em baixo, é auto-repeat. Ao contrário de seguir os
            // key-ups à mão, isto não fica preso quando um key-up se perde (Win+L, UIPI).
            let repeat = is_held(vk);
            send(Event::KeyDown { key, vk, repeat, mods: modifiers() });
        }
    }
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

/// O nome do executável é resolvido no agregador; aqui só se lê o PID.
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
            // pt vem sempre em coordenadas físicas (per-monitor aware).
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
