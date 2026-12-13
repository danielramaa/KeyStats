//! Visual area (on the left): a child window drawn with GDI using double buffering.
//! Paints the current view and forwards the mouse (move, leave, click) to the main window.

use std::cell::Cell;
use std::ptr;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, COLOR_BTNSHADOW, COLOR_WINDOW, CreateCompatibleBitmap, CreateCompatibleDC,
    DeleteDC, DeleteObject, EndPaint, FillRect, FrameRect, GetSysColorBrush, PAINTSTRUCT, SRCCOPY,
    SelectObject,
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
    /// We already asked Windows for WM_MOUSELEAVE for this pass of the mouse.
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

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // The background is painted in WM_PAINT, in the buffer: erasing here only caused flicker.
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

/// Mouse coordinates from lParam (signed, because of other monitors).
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
            // Draws everything on an off-screen bitmap and copies it in one go.
            let mem = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, w, h);
            let old_bmp = SelectObject(mem, bmp);

            FillRect(mem, &rc, GetSysColorBrush(COLOR_WINDOW));

            let old_font = SelectObject(mem, super::FONT.get());
            match super::VIEW.get() {
                View::Keyboard => keyboard_view::paint(mem, &rc, super::FONT.get(), super::LOG_SCALE.get()),
                View::Mouse => mouse_view::paint(mem, &rc, super::FONT.get(), super::LOG_SCALE.get()),
                View::Activity => activity_view::paint(mem, &rc, super::FONT.get()),
                // The Applications view uses a list in place of this area (which is hidden).
                View::Apps => {}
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
