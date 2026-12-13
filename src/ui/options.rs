//! Options window: start with Windows, program-generated input, exclusion list and
//! deleting the data. Changes apply immediately, without restarting the app.
//!
//! It behaves like a dialog: while it is open, the main window is disabled, and
//! Tab, Enter and Esc work thanks to the message loop's `IsDialogMessageW`.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::ptr;
use std::sync::Once;
use std::sync::mpsc;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_BTNFACE, DeleteObject, HBRUSH, HFONT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::BST_CHECKED;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON,
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOVSCROLL, ES_MULTILINE,
    ES_WANTRETURN, GetWindowTextLengthW, GetWindowTextW, HMENU, IDC_ARROW, IDCANCEL, IDOK, IDYES,
    LoadCursorW, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_YESNO,
    MessageBoxW, RegisterClassW, SW_SHOW, SendMessageW, SetForegroundWindow, SetWindowTextW,
    ShowWindow, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_CAPTION,
    WS_CHILD, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_GROUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use super::{CONTEXT, message_font, scale};
use crate::aggregator::Msg;
use crate::db::{Db, parse_app_list};
use crate::{autostart, hooks, update, win};

const CLASS: &str = "KeyStatsOptions";
const ID_AUTOSTART: usize = 201;
const ID_INJECTED: usize = 202;
const ID_DELETE: usize = 204;
const ID_UPDATES: usize = 205;
/// A long path gets a "…" in the middle instead of being cut off at the end.
const SS_PATHELLIPSIS: u32 = 0x8000;

#[derive(Clone, Copy)]
struct Controls {
    autostart: HWND,
    injected: HWND,
    updates: HWND,
    excluded: HWND,
    data_label: HWND,
}

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
    /// Window that stays disabled while the options are open.
    static OWNER: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
    static CONTROLS: Cell<Option<Controls>> = const { Cell::new(None) };
    static FONT: Cell<HFONT> = const { Cell::new(ptr::null_mut()) };
    /// Own connection: the options can open without the main window.
    static DB: RefCell<Option<Db>> = const { RefCell::new(None) };
}

pub fn window() -> HWND {
    WINDOW.get()
}

/// Opens the options (or brings the already open ones to the front).
pub fn open(owner: HWND) {
    let existing = window();
    if !existing.is_null() {
        unsafe { SetForegroundWindow(existing) };
        return;
    }
    unsafe {
        let hinstance = GetModuleHandleW(ptr::null());
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let class = win::wide(CLASS);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance,
                hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_BTNFACE + 1) as usize as HBRUSH,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassW(&wc);
        });

        OWNER.set(owner);
        let dpi = if owner.is_null() { GetDpiForSystem() } else { GetDpiForWindow(owner) };
        let (class, title) = (win::wide(CLASS), win::wide(&format!("KeyStats {} — Options", update::CURRENT)));
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class.as_ptr(),
            title.as_ptr(),
            WS_CAPTION | WS_SYSMENU,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            scale(560, dpi),
            scale(498, dpi),
            owner,
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        if !owner.is_null() {
            EnableWindow(owner, 0);
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            WINDOW.set(hwnd);
            on_create(hwnd);
            0
        }
        WM_COMMAND => {
            let (id, code) = (wparam & 0xFFFF, ((wparam >> 16) & 0xFFFF) as u32);
            match id {
                id if id == IDOK as usize => {
                    if save(hwnd) {
                        unsafe { DestroyWindow(hwnd) };
                    }
                }
                id if id == IDCANCEL as usize => unsafe {
                    DestroyWindow(hwnd);
                },
                ID_DELETE if code == BN_CLICKED => delete_all(hwnd),
                _ => {}
            }
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            let owner = OWNER.replace(ptr::null_mut());
            if !owner.is_null() {
                // Re-enable before the window disappears, so the focus goes back to the main one.
                unsafe {
                    EnableWindow(owner, 1);
                    SetForegroundWindow(owner);
                }
            }
            WINDOW.set(ptr::null_mut());
            CONTROLS.set(None);
            DB.set(None);
            let font = FONT.replace(ptr::null_mut());
            if !font.is_null() {
                unsafe { DeleteObject(font) };
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn control(parent: HWND, class: &str, text: &str, style: u32, ex: u32, id: usize, rect: (i32, i32, i32, i32)) -> HWND {
    let (class, text) = (win::wide(class), win::wide(text));
    let (x, y, w, h) = rect;
    unsafe {
        CreateWindowExW(
            ex,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w,
            h,
            parent,
            id as HMENU,
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    }
}

fn on_create(hwnd: HWND) {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let s = |v: i32| scale(v, dpi);
    let db_path = CONTEXT.with_borrow(|c| c.as_ref().map(|c| c.db_path.clone()));
    DB.set(db_path.as_ref().and_then(|p| Db::open(p).ok()));

    let (m, w) = (s(16), s(512));
    unsafe {
        let check = WS_TABSTOP | BS_AUTOCHECKBOX as u32;
        let autostart = control(hwnd, "BUTTON", "Start with Windows", check | WS_GROUP, 0, ID_AUTOSTART, (m, m, w, s(24)));
        let injected = control(
            hwnd,
            "BUTTON",
            "Also count input generated by programs (AutoHotkey, SendInput…)",
            check,
            0,
            ID_INJECTED,
            (m, m + s(28), w, s(24)),
        );
        let updates = control(
            hwnd,
            "BUTTON",
            "Check for updates when KeyStats starts (asks before installing)",
            check,
            0,
            ID_UPDATES,
            (m, m + s(56), w, s(24)),
        );
        let label = control(
            hwnd,
            "STATIC",
            "Excluded applications: while one of these is focused, keys do not count \
             (clicks and time do). One per line, just the .exe name.",
            0,
            0,
            0,
            (m, m + s(96), w, s(36)),
        );
        let edit_style = WS_TABSTOP | WS_GROUP | WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
        let excluded = control(hwnd, "EDIT", "", edit_style, WS_EX_CLIENTEDGE, 0, (m, m + s(136), w, s(140)));
        let data_label = control(hwnd, "STATIC", "", SS_PATHELLIPSIS, 0, 0, (m, m + s(290), w, s(20)));
        let delete = control(
            hwnd,
            "BUTTON",
            "Delete all data…",
            WS_TABSTOP | BS_PUSHBUTTON as u32,
            0,
            ID_DELETE,
            (m, m + s(316), s(200), s(30)),
        );
        let bottom = m + s(378);
        let ok_style = WS_TABSTOP | WS_GROUP | BS_DEFPUSHBUTTON as u32;
        let ok = control(hwnd, "BUTTON", "OK", ok_style, 0, IDOK as usize, (m + w - s(208), bottom, s(100), s(30)));
        let cancel_style = WS_TABSTOP | BS_PUSHBUTTON as u32;
        let cancel = control(hwnd, "BUTTON", "Cancel", cancel_style, 0, IDCANCEL as usize, (m + w - s(100), bottom, s(100), s(30)));

        let font = message_font(dpi);
        for c in [autostart, injected, updates, label, excluded, data_label, delete, ok, cancel] {
            SendMessageW(c, WM_SETFONT, font as usize, 1);
        }
        FONT.set(font);

        let set_check = |c: HWND, on: bool| SendMessageW(c, BM_SETCHECK, if on { BST_CHECKED as usize } else { 0 }, 0);
        set_check(autostart, autostart::is_enabled(autostart::VALUE_NAME));
        set_check(injected, hooks::count_injected());
        set_check(updates, DB.with_borrow(|db| db.as_ref().is_none_or(Db::check_updates)));
        let apps = DB.with_borrow(|db| db.as_ref().map(Db::excluded_apps).unwrap_or_default());
        let text = win::wide(&apps.join("\r\n"));
        SetWindowTextW(excluded, text.as_ptr());

        CONTROLS.set(Some(Controls { autostart, injected, updates, excluded, data_label }));
    }
    update_data_label(db_path.as_deref());
}

/// "Data: C:\…\stats.db (1.2 MB)", also counting the WAL file.
fn update_data_label(path: Option<&Path>) {
    let Some(c) = CONTROLS.get() else { return };
    let text = match path {
        Some(p) => {
            let size: u64 = ["", "-wal"]
                .iter()
                .filter_map(|ext| std::fs::metadata(format!("{}{ext}", p.display())).ok())
                .map(|m| m.len())
                .sum();
            let mb = format!("{:.1}", size as f64 / 1_000_000.0);
            format!("Data: {} ({mb} MB)", p.display())
        }
        None => "Data: database unavailable".into(),
    };
    let text = win::wide(&text);
    unsafe { SetWindowTextW(c.data_label, text.as_ptr()) };
}

fn is_checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) == BST_CHECKED as isize }
}

fn text_of(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn message(owner: HWND, text: &str, style: u32) -> i32 {
    let (text, caption) = (win::wide(text), win::wide("KeyStats"));
    super::modal(|| unsafe { MessageBoxW(owner, text.as_ptr(), caption.as_ptr(), style) })
}

/// Saves and applies the options. Returns `false` if something failed (the window stays open).
fn save(hwnd: HWND) -> bool {
    let Some(c) = CONTROLS.get() else { return true };
    let apps = parse_app_list(&text_of(c.excluded));
    let injected = is_checked(c.injected);
    // Takes effect on the next start.
    let updates = is_checked(c.updates);

    let saved = DB.with_borrow(|db| -> Result<(), String> {
        let db = db.as_ref().ok_or("the database is not open")?;
        db.set_excluded_apps(&apps).map_err(|e| e.to_string())?;
        db.set_count_injected(injected).map_err(|e| e.to_string())?;
        db.set_check_updates(updates).map_err(|e| e.to_string())
    });
    if let Err(e) = saved {
        message(hwnd, &format!("Could not save the options: {e}"), MB_OK | MB_ICONERROR);
        return false;
    }

    hooks::set_count_injected(injected);
    CONTEXT.with_borrow(|ctx| {
        if let Some(ctx) = ctx {
            let _ = ctx.tx.send(Msg::SetExcluded(apps));
        }
    });

    let autostart_on = is_checked(c.autostart);
    if autostart_on != autostart::is_enabled(autostart::VALUE_NAME)
        && let Err(e) = autostart::set(autostart_on)
    {
        message(hwnd, &format!("Could not change the start with Windows setting: {e}"), MB_OK | MB_ICONERROR);
        return false;
    }
    true
}

fn delete_all(hwnd: HWND) {
    let question = "Delete all collected statistics?\n\n\
                    The options are kept as they are. This cannot be undone.";
    if message(hwnd, question, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES {
        return;
    }
    // The aggregator does the deleting: it is the writer, and this way it also clears what it holds in memory.
    let result = CONTEXT.with_borrow(|ctx| -> Result<(), String> {
        let ctx = ctx.as_ref().ok_or("the app is not ready yet")?;
        let (ack_tx, ack_rx) = mpsc::channel();
        ctx.tx.send(Msg::DeleteAll(ack_tx)).map_err(|_| "collection has already stopped")?;
        ack_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| "the aggregator did not respond")?
    });
    match result {
        Ok(()) => {
            message(hwnd, "The data was deleted.", MB_OK | MB_ICONINFORMATION);
            let path = CONTEXT.with_borrow(|c| c.as_ref().map(|c| c.db_path.clone()));
            update_data_label(path.as_deref());
            super::data_changed();
        }
        Err(e) => {
            message(hwnd, &format!("Could not delete the data: {e}"), MB_OK | MB_ICONERROR);
        }
    }
}
