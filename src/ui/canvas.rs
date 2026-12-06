//! Área do visual (à esquerda): uma janela filha desenhada em GDI com double buffering.
//! Nesta fase só mostra o que vai aparecer em cada vista.

use std::ptr;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, COLOR_BTNSHADOW, COLOR_GRAYTEXT, COLOR_WINDOW, CreateCompatibleBitmap,
    CreateCompatibleDC, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, FillRect, FrameRect, GetSysColor, GetSysColorBrush, PAINTSTRUCT, SRCCOPY,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, GetClientRect, IDC_ARROW,
    LoadCursorW, RegisterClassW, WM_ERASEBKGND, WM_PAINT, WNDCLASSW, WS_CHILD, WS_VISIBLE,
};

use super::View;
use crate::win::wide;

const CLASS: &str = "KeyStatsCanvas";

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
        View::Keyboard => "Heatmap do teclado (fase 5)",
        View::Mouse => "Heatmap dos cliques no ecrã (fase 6)",
        View::Activity => "Grelha dia da semana × hora (fase 7)",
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
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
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
            FrameRect(mem, &rc, GetSysColorBrush(COLOR_BTNSHADOW));

            let old_font = SelectObject(mem, super::FONT.get());
            SetBkMode(mem, TRANSPARENT as i32);
            SetTextColor(mem, GetSysColor(COLOR_GRAYTEXT));
            let text = wide(placeholder(super::VIEW.get()));
            let mut text_rc = rc;
            DrawTextW(
                mem,
                text.as_ptr(),
                -1,
                &mut text_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(mem, old_font);

            BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old_bmp);
            DeleteObject(bmp);
            DeleteDC(mem);
        }
        EndPaint(hwnd, &ps);
    }
}
