//! Tray icon and the invisible window that receives the system messages: clicks on the
//! icon, Explorer restarts (`TaskbarCreated`) and session end (flush before shutting down).

use std::cell::Cell;
use std::ffi::c_void;
use std::mem;
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, HICON, HMENU,
    IsDialogMessageW, MENU_ITEM_FLAGS, MF_CHECKED, MF_DEFAULT, MF_SEPARATOR, MF_STRING, MSG,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CONTEXTMENU,
    WM_DESTROY, WM_ENDSESSION, WM_NULL, WM_QUERYENDSESSION, WNDCLASSW, WS_OVERLAPPED,
};

use crate::{Workers, autostart, hooks, icon, ui, win};

const CLASS: &str = "KeyStatsTray";
const WM_TRAY: u32 = WM_APP + 1;
const WM_QUIT_REQUEST: u32 = WM_APP + 2;
/// Open the main window (also sent by a second instance of the `.exe`).
const WM_OPEN_REQUEST: u32 = WM_APP + 3;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
const TRAY_ID: u32 = 1;

const ID_OPEN: usize = 1;
const ID_PAUSE: usize = 2;
const ID_AUTOSTART: usize = 3;
const ID_QUIT: usize = 4;
const ID_OPTIONS: usize = 5;

static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static WORKERS: Mutex<Option<Workers>> = Mutex::new(None);

thread_local! {
    /// (collecting, paused). Created once, on the UI thread.
    static ICONS: Cell<(HICON, HICON)> = const { Cell::new((ptr::null_mut(), ptr::null_mut())) };
}

/// Creates the icon and runs the message loop until "Quit". Shuts down the collection threads
/// (with the final flush) before returning.
pub fn run(workers: Workers, ui_context: ui::Context) -> Result<(), String> {
    *WORKERS.lock().unwrap() = Some(workers);
    ui::init(ui_context);
    let result = unsafe { create_and_loop() };
    shutdown_workers();
    result
}

/// Asks the UI to quit, from any thread (e.g. Ctrl+C in the debug console).
pub fn request_quit() {
    let hwnd = WINDOW.load(Ordering::SeqCst);
    if !hwnd.is_null() {
        unsafe { PostMessageW(hwnd, WM_QUIT_REQUEST, 0, 0) };
    }
}

/// Asks the instance that is already running to open its window. Returns `false` if it
/// cannot be found.
pub fn open_in_running_instance() -> bool {
    let class = win::wide(CLASS);
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), ptr::null());
        !hwnd.is_null() && PostMessageW(hwnd, WM_OPEN_REQUEST, 0, 0) != 0
    }
}

unsafe fn create_and_loop() -> Result<(), String> {
    unsafe {
        let hinstance = GetModuleHandleW(ptr::null());
        let class = win::wide(CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            lpszClassName: class.as_ptr(),
            ..mem::zeroed()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(format!("RegisterClassW failed: {}", GetLastError()));
        }
        // Top-level window that is never shown. It cannot be "message-only": those do not
        // receive WM_QUERYENDSESSION or TaskbarCreated.
        let title = win::wide("KeyStats");
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            return Err(format!("CreateWindowExW failed: {}", GetLastError()));
        }
        WINDOW.store(hwnd, Ordering::SeqCst);
        let taskbar_created = win::wide("TaskbarCreated");
        TASKBAR_CREATED.store(RegisterWindowMessageW(taskbar_created.as_ptr()), Ordering::SeqCst);
        ICONS.set((icon::make(false), icon::make(true)));
        add_icon(hwnd);

        let mut msg: MSG = mem::zeroed();
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            // Tab, arrows, Enter and Esc between the windows' controls (options first).
            let handled = [ui::options_window(), ui::main_window()]
                .into_iter()
                .any(|w| !w.is_null() && IsDialogMessageW(w, &msg) != 0);
            if handled {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        WINDOW.store(ptr::null_mut(), Ordering::SeqCst);
        let (active, paused) = ICONS.get();
        DestroyIcon(active);
        DestroyIcon(paused);
    }
    Ok(())
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            // With NOTIFYICON_VERSION_4, the event comes in the low word of lParam.
            match (lparam & 0xFFFF) as u32 {
                WM_CONTEXTMENU => show_menu(hwnd),
                NIN_SELECT | NIN_KEYSELECT => ui::open(),
                _ => {}
            }
            0
        }
        WM_OPEN_REQUEST => {
            ui::open();
            0
        }
        WM_QUIT_REQUEST => {
            quit(hwnd);
            0
        }
        // Let Windows end the session; the flush happens in WM_ENDSESSION.
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION => {
            if wparam != 0 {
                // Once we return, the process can be terminated at any moment.
                shutdown_workers();
            }
            0
        }
        WM_DESTROY => {
            ui::close();
            remove_icon(hwnd);
            unsafe { PostQuitMessage(0) };
            0
        }
        // Explorer restarted (or started after us): the icon has to be added again.
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            add_icon(hwnd);
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn show_menu(hwnd: HWND) {
    let paused = hooks::is_paused();
    let autostart_on = autostart::is_enabled(autostart::VALUE_NAME);
    let checked = |on: bool| if on { MF_CHECKED } else { 0 };

    let cmd = unsafe {
        let menu = CreatePopupMenu();
        append(menu, MF_STRING | MF_DEFAULT, ID_OPEN, "Open");
        append(menu, MF_STRING | checked(paused), ID_PAUSE, "Pause collection");
        append(menu, MF_STRING | checked(autostart_on), ID_AUTOSTART, "Start with Windows");
        append(menu, MF_STRING, ID_OPTIONS, "Options…");
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        append(menu, MF_STRING, ID_QUIT, "Quit");

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // Without this the menu does not close when clicking outside it.
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        cmd as usize
    };

    match cmd {
        ID_OPEN => ui::open(),
        ID_PAUSE => {
            hooks::set_paused(!paused);
            update_icon(hwnd);
        }
        ID_AUTOSTART => set_autostart(!autostart_on),
        ID_OPTIONS => ui::open_options(),
        ID_QUIT => quit(hwnd),
        _ => {}
    }
}

/// Quits (destroys the tray window and with it the main one), unless a dialog is open:
/// in that case the UI asks to quit again when it closes.
fn quit(hwnd: HWND) {
    if ui::can_quit_now() {
        unsafe { DestroyWindow(hwnd) };
    }
}

unsafe fn append(menu: HMENU, flags: MENU_ITEM_FLAGS, id: usize, text: &str) {
    let text = win::wide(text);
    unsafe { AppendMenuW(menu, flags, id, text.as_ptr()) };
}

fn set_autostart(enable: bool) {
    if let Err(e) = autostart::set(enable) {
        win::message_box(&format!("Could not change the start with Windows setting: {e}"), true);
    }
}

fn notify_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let paused = hooks::is_paused();
    let (active_icon, paused_icon) = ICONS.get();
    let tip = if paused { "KeyStats — paused" } else { "KeyStats — collecting" };

    let mut nid: NOTIFYICONDATAW = unsafe { mem::zeroed() };
    nid.cbSize = mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ID;
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = if paused { paused_icon } else { active_icon };
    for (dst, src) in nid.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *dst = src;
    }
    nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    nid
}

fn add_icon(hwnd: HWND) {
    let nid = notify_data(hwnd);
    unsafe {
        // Fails if Explorer has not started yet; in that case TaskbarCreated arrives later.
        if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
            Shell_NotifyIconW(NIM_SETVERSION, &nid);
        }
    }
}

fn update_icon(hwnd: HWND) {
    let nid = notify_data(hwnd);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

fn remove_icon(hwnd: HWND) {
    let nid = notify_data(hwnd);
    unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

/// Stops collection and does the final flush. Only does anything the first time.
fn shutdown_workers() {
    let workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(workers) = workers {
        workers.shutdown();
    }
}
