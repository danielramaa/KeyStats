//! Área do visual (à esquerda): uma janela filha desenhada em GDI com double buffering.
//! Desenha a vista atual e passa o rato (movimento, saída, clique) para a janela principal.

use std::cell::Cell;
use std::ptr;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, COLOR_BTNSHADOW, COLOR_GRAYTEXT, COLOR_WINDOW, CreateCompatibleBitmap,
    CreateCompatibleDC, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, FillRect, FrameRect, GetSysColor, GetSysColorBrush, PAINTSTRUCT, SRCCOPY,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, GetClientRect, IDC_ARROW,
    LoadCursorW, RegisterClassW, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW,
    WS_CHILD, WS_VISIBLE,
};

use super::{View, activity_view, keyboard_view, mouse_view};
use crate::win::wide;

const CLASS: &str = "KeyStatsCanvas";
const WM_MOUSELEAVE: u32 = 0x02A3;

thread_local! {
    /// Já pedimos ao Windows o WM_MOUSELEAVE para esta passagem do rato.
    static TRACKING: Cell<bool> = const { Cell::new(false) };
}

pub fn register(hinstance: HINSTANCE) {
    let class = wide(CLASS);
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        lpszClassName: class.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    unsafe { RegisterClassW(&wc) };
}

pub fn create(parent: HWND, hinstance: HINSTANCE) -> HWND {
    let class = wide(CLASS);
    unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            ptr::null(),
            WS_CHILD | WS_VISIBLE,
            0,
            0,
            0,
            0,
            parent,
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    }
}

fn placeholder(view: View) -> &'static str {
    match view {
        View::Keyboard | View::Mouse | View::Activity => "",
        View::Apps => "Lista de aplicações (fase 8)",
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // O fundo é pintado no WM_PAINT, no buffer: apagar aqui só causava piscar.
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_MOUSEMOVE => {
            if !TRACKING.replace(true) {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe { TrackMouseEvent(&mut tme) };
            }
            let (x, y) = point(lparam);
            super::on_canvas_mouse_move(x, y);
            0
        }
        WM_MOUSELEAVE => {
            TRACKING.set(false);
            super::on_canvas_mouse_leave();
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point(lparam);
            super::on_canvas_click(x, y);
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Coordenadas do rato de lParam (com sinal, por causa de outros monitores).
fn point(lparam: LPARAM) -> (i32, i32) {
    ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32)
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right, rc.bottom);

        if w > 0 && h > 0 {
            // Desenha tudo num bitmap fora do ecrã e copia de uma vez.
            let mem = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, w, h);
            let old_bmp = SelectObject(mem, bmp);

            FillRect(mem, &rc, GetSysColorBrush(COLOR_WINDOW));

            let old_font = SelectObject(mem, super::FONT.get());
            match super::VIEW.get() {
                View::Keyboard => keyboard_view::paint(mem, &rc, super::FONT.get(), super::LOG_SCALE.get()),
                View::Mouse => mouse_view::paint(mem, &rc, super::FONT.get(), super::LOG_SCALE.get()),
                View::Activity => activity_view::paint(mem, &rc, super::FONT.get()),
                view => {
                    SetBkMode(mem, TRANSPARENT as i32);
                    SetTextColor(mem, GetSysColor(COLOR_GRAYTEXT));
                    let text = wide(placeholder(view));
                    let mut text_rc = rc;
                    DrawTextW(
                        mem,
                        text.as_ptr(),
                        -1,
                        &mut text_rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
            }
            SelectObject(mem, old_font);
            FrameRect(mem, &rc, GetSysColorBrush(COLOR_BTNSHADOW));

            BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old_bmp);
            DeleteObject(bmp);
            DeleteDC(mem);
        }
        EndPaint(hwnd, &ps);
    }
}
