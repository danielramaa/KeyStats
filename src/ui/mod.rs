//! Main window: view and period buttons at the top, the visual on the left and the
//! Statistics panel on the right.
//!
//! The window is created when opened and destroyed when closed, so it uses no memory
//! while the app is only in the tray. The chosen view and period persist between openings.
//! Everything runs on the UI thread (the same as the tray), so the state lives in `thread_local`.

mod activity_view;
mod apps_view;
mod canvas;
mod draw;
mod export;
mod format;
mod heat;
mod keyboard_view;
mod layout_pt;
mod list;
mod monitors;
mod mouse_view;
mod options;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::ptr;
use std::sync::Once;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, CreateFontIndirectW, DeleteObject, HBRUSH, HFONT, InvalidateRect,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    BST_CHECKED, ICC_LISTVIEW_CLASSES, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX,
    InitCommonControlsEx, LVIF_STATE, LVIS_SELECTED, LVN_COLUMNCLICK, LVN_ITEMCHANGED, NMHDR,
    NMLISTVIEW,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX, BS_AUTORADIOBUTTON, BS_PUSHBUTTON,
    BS_PUSHLIKE, CB_ADDSTRING, SW_HIDE, SW_SHOW,
    CB_GETCURSEL, CB_SETCURSEL, CBN_SELCHANGE, CBS_DROPDOWNLIST, CW_USEDEFAULT, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyWindow, GetClientRect, GetSystemMetrics, GetWindowRect,
    HICON, HMENU, ICON_BIG, ICON_SMALL, IDC_ARROW, IDYES, IsIconic, KillTimer, LoadCursorW,
    MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_YESNO,
    MINMAXINFO, MessageBoxW,
    CS_HREDRAW, CS_VREDRAW, MoveWindow, NONCLIENTMETRICSW, RegisterClassW, SM_CXICON, SM_CXSMICON,
    SPI_GETNONCLIENTMETRICS, SPI_GETWORKAREA, SystemParametersInfoW, SW_RESTORE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, WM_CLOSE, WM_COMMAND,
    WM_CREATE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_GETMINMAXINFO, WM_NCDESTROY, WM_NOTIFY, WM_SETFONT, WM_SETICON,
    WM_SIZE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_GROUP, WS_OVERLAPPEDWINDOW,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::aggregator::Msg;
use crate::db::Db;
use crate::{icon, update, win};
use list::{Group, row};

const CLASS: &str = "KeyStatsMain";
const SS_RIGHT: u32 = 0x2;
const SS_CENTERIMAGE: u32 = 0x200;

const ID_VIEW_FIRST: usize = 100;
const ID_PERIOD: usize = 110;
const ID_LOG_SCALE: usize = 111;
const ID_BUTTONS: usize = 112;
const ID_APPS: usize = 113;
const ID_EXPORT: usize = 114;
const ID_OPTIONS: usize = 115;
const REFRESH_TIMER: usize = 1;
/// While the window is open, the numbers refresh on their own.
const REFRESH_MS: u32 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Keyboard,
    Mouse,
    Activity,
    Apps,
}

impl View {
    const ALL: [View; 4] = [View::Keyboard, View::Mouse, View::Activity, View::Apps];

    fn label(self) -> &'static str {
        match self {
            View::Keyboard => "Keyboard",
            View::Mouse => "Mouse",
            View::Activity => "Activity",
            View::Apps => "Applications",
        }
    }

    /// For file names (no accents or spaces).
    fn slug(self) -> &'static str {
        match self {
            View::Keyboard => "keyboard",
            View::Mouse => "mouse",
            View::Activity => "activity",
            View::Apps => "applications",
        }
    }

    /// Views with a heatmap, where the logarithmic scale makes sense.
    fn has_heatmap(self) -> bool {
        matches!(self, View::Keyboard | View::Mouse)
    }
}

/// (combo text, days back from today; `None` = all time)
const PERIODS: [(&str, Option<u32>); 4] =
    [("Today", Some(0)), ("7 days", Some(6)), ("30 days", Some(29)), ("All time", None)];

/// What the window needs from the rest of the app.
pub struct Context {
    pub db_path: PathBuf,
    pub tx: Sender<Msg>,
}

#[derive(Clone, Copy)]
struct Controls {
    main: HWND,
    views: [HWND; 4],
    buttons_label: HWND,
    buttons: HWND,
    log_scale: HWND,
    period_label: HWND,
    period: HWND,
    canvas: HWND,
    /// Applications list: takes the place of the visual area in the Applications view.
    apps_list: HWND,
    panel_title: HWND,
    panel_list: HWND,
    export: HWND,
    options: HWND,
}

impl Controls {
    const NONE: Controls = Controls {
        main: ptr::null_mut(),
        views: [ptr::null_mut(); 4],
        buttons_label: ptr::null_mut(),
        buttons: ptr::null_mut(),
        log_scale: ptr::null_mut(),
        period_label: ptr::null_mut(),
        period: ptr::null_mut(),
        canvas: ptr::null_mut(),
        apps_list: ptr::null_mut(),
        panel_title: ptr::null_mut(),
        panel_list: ptr::null_mut(),
        export: ptr::null_mut(),
        options: ptr::null_mut(),
    };

    fn children(&self) -> impl Iterator<Item = HWND> {
        let fixed = [
            self.buttons_label,
            self.buttons,
            self.log_scale,
            self.period_label,
            self.period,
            self.canvas,
            self.apps_list,
            self.panel_title,
            self.panel_list,
            self.export,
            self.options,
        ];
        self.views.into_iter().chain(fixed)
    }
}

thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    static CONTROLS: Cell<Controls> = const { Cell::new(Controls::NONE) };
    static FONT: Cell<HFONT> = const { Cell::new(ptr::null_mut()) };
    static DPI: Cell<u32> = const { Cell::new(96) };
    /// (small, big) of the window; destroyed in WM_NCDESTROY.
    static ICONS: Cell<(HICON, HICON)> = const { Cell::new((ptr::null_mut(), ptr::null_mut())) };
    /// Read connection, open only while the window exists.
    static DB: RefCell<Option<Db>> = const { RefCell::new(None) };
    // Kept between openings of the window.
    static VIEW: Cell<View> = const { Cell::new(View::Keyboard) };
    static PERIOD: Cell<usize> = const { Cell::new(0) };
    static LOG_SCALE: Cell<bool> = const { Cell::new(true) };
}

/// Pixels at 96 DPI → pixels at the window's DPI.
fn px(v: i32) -> i32 {
    scale(v, DPI.get())
}

/// Called once by the tray, on the UI thread.
pub fn init(context: Context) {
    CONTEXT.set(Some(context));
}

/// Main window, if open (for the message loop's `IsDialogMessageW`).
pub fn main_window() -> HWND {
    CONTROLS.get().main
}

/// Opens the window, or brings the one already open to the front.
pub fn open() {
    let main = main_window();
    unsafe {
        if !main.is_null() {
            if IsIconic(main) != 0 {
                ShowWindow(main, SW_RESTORE);
            }
            SetForegroundWindow(main);
            return;
        }

        let hinstance = GetModuleHandleW(ptr::null());
        register_classes(hinstance);
        let dpi = GetDpiForSystem();
        // Big enough for the keyboard to have numbers inside the keys, but no more than
        // 90 % of the work area.
        let mut work: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut _, 0);
        let width = scale(1240, dpi).min((work.right - work.left) * 9 / 10);
        let height = scale(720, dpi).min((work.bottom - work.top) * 9 / 10);
        let class = win::wide(CLASS);
        // "KeyStats 0.2.0": the version is always visible in the title bar.
        let title = win::wide(&format!("KeyStats {}", update::CURRENT));
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            win::message_box("Could not open the KeyStats window.", true);
            return;
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
    }
}

thread_local! {
    /// Open modal dialogs (save, MessageBox). Destroying the windows in the middle of one of them
    /// crashed the app (the save dialog runs inside the main window's WM_COMMAND).
    static MODAL_DEPTH: Cell<u32> = const { Cell::new(0) };
    /// Quit was requested with a dialog open: quit when it closes.
    static QUIT_PENDING: Cell<bool> = const { Cell::new(false) };
}

/// Runs a modal dialog. If quit is requested meanwhile, it is deferred until the dialog closes.
fn modal<T>(dialog: impl FnOnce() -> T) -> T {
    MODAL_DEPTH.set(MODAL_DEPTH.get() + 1);
    let result = dialog();
    MODAL_DEPTH.set(MODAL_DEPTH.get() - 1);
    if MODAL_DEPTH.get() == 0 && QUIT_PENDING.replace(false) {
        crate::tray::request_quit();
    }
    result
}

/// Message box over the main window (if open), counted as a modal dialog.
fn message(text: &str, style: u32) -> i32 {
    let (text, caption) = (win::wide(text), win::wide("KeyStats"));
    let owner = main_window();
    modal(|| unsafe { MessageBoxW(owner, text.as_ptr(), caption.as_ptr(), style | MB_SETFOREGROUND) })
}

/// Yes/No question (e.g. from the tray). `true` if the answer is Yes.
pub fn ask(text: &str) -> bool {
    message(text, MB_YESNO | MB_ICONQUESTION) == IDYES
}

/// Information or error message (e.g. from the tray).
pub fn tell(text: &str, error: bool) {
    message(text, MB_OK | if error { MB_ICONERROR } else { MB_ICONINFORMATION });
}

/// The tray asks before quitting. `false` if a dialog is open: in that case the app quits
/// on its own when it closes.
pub fn can_quit_now() -> bool {
    if MODAL_DEPTH.get() > 0 {
        QUIT_PENDING.set(true);
        return false;
    }
    true
}

/// Options window, if open (for the message loop's `IsDialogMessageW`).
pub fn options_window() -> HWND {
    options::window()
}

/// Opens the options, on top of the main window if it is open.
pub fn open_options() {
    options::open(main_window());
}

/// The data changed from outside (e.g. it was deleted): re-read if the window is open.
fn data_changed() {
    if !main_window().is_null() {
        refresh();
    }
}

/// Closes the window if open (when quitting the app).
pub fn close() {
    let main = main_window();
    if !main.is_null() {
        unsafe { DestroyWindow(main) };
    }
}

fn register_classes(hinstance: HINSTANCE) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_LISTVIEW_CLASSES,
        };
        InitCommonControlsEx(&icc);

        let class = win::wide(CLASS);
        let wc = WNDCLASSW {
            // Redraws the whole background on resize; without this, remnants of the
            // controls stayed at their old positions when shrinking the window.
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as usize as HBRUSH,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        canvas::register(hinstance);
    });
}

fn scale(px: i32, dpi: u32) -> i32 {
    px * dpi as i32 / 96
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            on_create(hwnd);
            0
        }
        WM_SIZE => {
            layout();
            0
        }
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam as *mut MINMAXINFO) };
            // Minimum width for the top bar to fit without overlaps.
            let dpi = DPI.get();
            mmi.ptMinTrackSize = POINT { x: scale(1040, dpi), y: scale(480, dpi) };
            0
        }
        WM_DISPLAYCHANGE => {
            // Monitor connected, disconnected or at another resolution: the outlines changed.
            if VIEW.get() == View::Mouse {
                reload();
            }
            0
        }
        WM_DPICHANGED => {
            // The window moved to a monitor with a different scale.
            DPI.set((wparam & 0xFFFF) as u32);
            apply_font();
            let r = unsafe { &*(lparam as *const RECT) };
            unsafe {
                SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            layout();
            0
        }
        WM_NOTIFY => {
            let hdr = unsafe { &*(lparam as *const NMHDR) };
            if hdr.idFrom == ID_APPS {
                on_apps_notify(hdr.code, lparam);
            }
            0
        }
        WM_COMMAND => {
            on_command(wparam & 0xFFFF, ((wparam >> 16) & 0xFFFF) as u32);
            0
        }
        WM_TIMER => {
            if wparam == REFRESH_TIMER {
                refresh();
            }
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            on_destroy(hwnd);
            0
        }
        WM_NCDESTROY => {
            // Last message: the icons are no longer in use.
            let (small, big) = ICONS.replace((ptr::null_mut(), ptr::null_mut()));
            unsafe {
                DestroyIcon(small);
                DestroyIcon(big);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn on_create(hwnd: HWND) {
    unsafe {
        let hinstance = GetModuleHandleW(ptr::null());
        DPI.set(GetDpiForWindow(hwnd));

        let small = icon::make_sized(GetSystemMetrics(SM_CXSMICON), false);
        let big = icon::make_sized(GetSystemMetrics(SM_CXICON), false);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big as isize);
        ICONS.set((small, big));

        let mut c = Controls { main: hwnd, ..Controls::NONE };
        for (i, view) in View::ALL.iter().enumerate() {
            // The first button starts the group; the arrows move between them.
            let group = if i == 0 { WS_GROUP } else { 0 };
            let style = WS_TABSTOP | group | (BS_AUTORADIOBUTTON | BS_PUSHLIKE) as u32;
            c.views[i] = child(hwnd, hinstance, "BUTTON", view.label(), style, ID_VIEW_FIRST + i);
        }
        // Button filter (Mouse view only).
        c.buttons_label = child(hwnd, hinstance, "STATIC", "Buttons:", SS_RIGHT | SS_CENTERIMAGE, 0);
        let combo_style = WS_TABSTOP | WS_GROUP | WS_VSCROLL | CBS_DROPDOWNLIST as u32;
        c.buttons = child(hwnd, hinstance, "COMBOBOX", "", combo_style, ID_BUTTONS);
        for (label, _) in mouse_view::FILTERS {
            let text = win::wide(label);
            SendMessageW(c.buttons, CB_ADDSTRING, 0, text.as_ptr() as isize);
        }
        SendMessageW(c.buttons, CB_SETCURSEL, mouse_view::filter(), 0);

        let check_style = WS_TABSTOP | WS_GROUP | BS_AUTOCHECKBOX as u32;
        c.log_scale = child(hwnd, hinstance, "BUTTON", "Logarithmic scale", check_style, ID_LOG_SCALE);
        let checked = if LOG_SCALE.get() { BST_CHECKED } else { 0 };
        SendMessageW(c.log_scale, BM_SETCHECK, checked as usize, 0);
        c.period_label = child(hwnd, hinstance, "STATIC", "Period:", SS_RIGHT | SS_CENTERIMAGE, 0);
        c.period = child(hwnd, hinstance, "COMBOBOX", "", combo_style, ID_PERIOD);
        for (label, _) in PERIODS {
            let text = win::wide(label);
            SendMessageW(c.period, CB_ADDSTRING, 0, text.as_ptr() as isize);
        }
        SendMessageW(c.period, CB_SETCURSEL, PERIOD.get(), 0);

        c.canvas = canvas::create(hwnd, hinstance);
        // Plain title instead of a frame (groupbox): the frame does not paint its interior and
        // left remnants when resizing.
        c.panel_title = child(hwnd, hinstance, "STATIC", "Statistics", SS_CENTERIMAGE, 0);
        c.panel_list = list::create(hwnd, 0, &[("Metric", false), ("Value", true)], false);
        c.apps_list = list::create(hwnd, ID_APPS, &apps_view::COLUMNS, true);
        let button = WS_TABSTOP | WS_GROUP | BS_PUSHBUTTON as u32;
        c.export = child(hwnd, hinstance, "BUTTON", "Export CSV…", button, ID_EXPORT);
        c.options = child(hwnd, hinstance, "BUTTON", "Options…", WS_TABSTOP | BS_PUSHBUTTON as u32, ID_OPTIONS);

        let current = View::ALL.iter().position(|v| *v == VIEW.get()).unwrap_or(0);
        SendMessageW(c.views[current], BM_SETCHECK, BST_CHECKED as usize, 0);
        CONTROLS.set(c);

        update_view_controls();
        apply_font();
        layout();
        CONTEXT.with_borrow(|ctx| {
            if let Some(ctx) = ctx {
                DB.set(Db::open(&ctx.db_path).ok());
            }
        });
        refresh();
        SetTimer(hwnd, REFRESH_TIMER, REFRESH_MS, None);
    }
}

fn on_destroy(hwnd: HWND) {
    unsafe { KillTimer(hwnd, REFRESH_TIMER) };
    CONTROLS.set(Controls::NONE);
    DB.set(None);
    let font = FONT.replace(ptr::null_mut());
    if !font.is_null() {
        unsafe { DeleteObject(font) };
    }
}

unsafe fn child(parent: HWND, hinstance: HINSTANCE, class: &str, text: &str, style: u32, id: usize) -> HWND {
    let (class, text) = (win::wide(class), win::wide(text));
    unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            text.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            0,
            0,
            parent,
            id as HMENU,
            hinstance,
            ptr::null(),
        )
    }
}

/// System message font (Segoe UI) at this DPI. Whoever creates it deletes it.
fn message_font(dpi: u32) -> HFONT {
    unsafe {
        let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
        ncm.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, ncm.cbSize, &mut ncm as *mut _ as *mut _, 0, dpi);
        CreateFontIndirectW(&ncm.lfMessageFont)
    }
}

fn apply_font() {
    unsafe {
        let font = message_font(DPI.get());
        for hwnd in CONTROLS.get().children() {
            SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
        }
        let old = FONT.replace(font);
        if !old.is_null() {
            DeleteObject(old);
        }
    }
}

fn layout() {
    let c = CONTROLS.get();
    if c.main.is_null() || c.panel_list.is_null() {
        return;
    }
    let dpi = DPI.get();
    let s = |px: i32| scale(px, dpi);
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(c.main, &mut rc);
        let (w, h) = (rc.right, rc.bottom);
        let (margin, bar_h, button_w, gap) = (s(12), s(28), s(100), s(6));

        for (i, button) in c.views.iter().enumerate() {
            MoveWindow(*button, margin + i as i32 * (button_w + gap), margin, button_w, bar_h, 1);
        }

        // The combo has a fixed height (depends on the font); the given height is the dropped-down list's.
        let combo_w = s(130);
        let combo_x = w - margin - combo_w;
        let mut combo_rc: RECT = std::mem::zeroed();
        GetWindowRect(c.period, &mut combo_rc);
        let combo_h = combo_rc.bottom - combo_rc.top;
        MoveWindow(c.period, combo_x, margin + (bar_h - combo_h) / 2, combo_w, s(200), 1);
        let label_w = s(70);
        let label_x = combo_x - gap - label_w;
        MoveWindow(c.period_label, label_x, margin, label_w, bar_h, 1);
        let log_w = s(150);
        let log_x = label_x - s(16) - log_w;
        MoveWindow(c.log_scale, log_x, margin, log_w, bar_h, 1);
        let buttons_w = s(110);
        let buttons_x = log_x - s(16) - buttons_w;
        MoveWindow(c.buttons, buttons_x, margin + (bar_h - combo_h) / 2, buttons_w, s(200), 1);
        let buttons_label_w = s(54);
        MoveWindow(c.buttons_label, buttons_x - gap - buttons_label_w, margin, buttons_label_w, bar_h, 1);

        // Fixed-width panel on the right; the visual gets the rest.
        let top = margin + bar_h + margin;
        let content_h = (h - top - margin).max(0);
        let panel_w = s(300);
        let panel_x = w - margin - panel_w;
        let title_h = s(22);
        MoveWindow(c.panel_title, panel_x, top, panel_w, title_h, 1);
        // Panel list and, below it, "Export CSV…" and "Options…" side by side.
        let button_h = s(30);
        let list_h = (content_h - title_h - button_h - gap).max(0);
        MoveWindow(c.panel_list, panel_x, top + title_h, panel_w, list_h, 1);
        let buttons_y = top + title_h + list_h + gap;
        let half = (panel_w - gap) / 2;
        MoveWindow(c.export, panel_x, buttons_y, half, button_h, 1);
        MoveWindow(c.options, panel_x + half + gap, buttons_y, panel_w - half - gap, button_h, 1);
        let visual_w = (panel_x - 2 * margin).max(0);
        MoveWindow(c.canvas, margin, top, visual_w, content_h, 1);
        MoveWindow(c.apps_list, margin, top, visual_w, content_h, 1);
        list::fit_columns_weighted(c.apps_list, &apps_view::WEIGHTS);
        list::fit_columns(c.panel_list, 0.55);
    }
}

fn on_command(id: usize, code: u32) {
    let c = CONTROLS.get();
    if (ID_VIEW_FIRST..ID_VIEW_FIRST + View::ALL.len()).contains(&id) && code == BN_CLICKED {
        let view = View::ALL[id - ID_VIEW_FIRST];
        if view != VIEW.replace(view) {
            update_view_controls();
            reload();
        }
    } else if id == ID_LOG_SCALE && code == BN_CLICKED {
        let checked = unsafe { SendMessageW(c.log_scale, BM_GETCHECK, 0, 0) } == BST_CHECKED as isize;
        LOG_SCALE.set(checked);
        invalidate_canvas();
    } else if id == ID_PERIOD && code == CBN_SELCHANGE {
        let sel = unsafe { SendMessageW(c.period, CB_GETCURSEL, 0, 0) };
        if (0..PERIODS.len() as isize).contains(&sel) {
            PERIOD.set(sel as usize);
            refresh();
        }
    } else if id == ID_EXPORT && code == BN_CLICKED {
        // Only read inside the borrow; the save dialog opens afterwards (see export::prepare).
        let prepared = DB.with_borrow(|db| {
            let (label, days) = PERIODS[PERIOD.get()];
            let start = db.as_ref().and_then(|db| db.period_start(days).ok());
            export::prepare(VIEW.get(), label, db.as_ref(), start)
        });
        export::save(c.main, prepared);
    } else if id == ID_OPTIONS && code == BN_CLICKED {
        options::open(c.main);
    } else if id == ID_BUTTONS && code == CBN_SELCHANGE {
        let sel = unsafe { SendMessageW(c.buttons, CB_GETCURSEL, 0, 0) };
        if sel >= 0 {
            mouse_view::set_filter(sel as usize);
            update_panel();
            invalidate_canvas();
        }
    }
}

/// Controls that only make sense in some views.
fn update_view_controls() {
    let c = CONTROLS.get();
    let visible = |on: bool| if on { SW_SHOW } else { SW_HIDE };
    let view = VIEW.get();
    unsafe {
        ShowWindow(c.log_scale, visible(view.has_heatmap()));
        ShowWindow(c.buttons_label, visible(view == View::Mouse));
        ShowWindow(c.buttons, visible(view == View::Mouse));
        ShowWindow(c.canvas, visible(view != View::Apps));
        ShowWindow(c.apps_list, visible(view == View::Apps));
    }
}

/// Notifications from the applications list: sort by column and selection change.
fn on_apps_notify(code: u32, lparam: LPARAM) {
    let list = CONTROLS.get().apps_list;
    let nm = unsafe { &*(lparam as *const NMLISTVIEW) };
    match code {
        LVN_COLUMNCLICK => apps_view::on_column_click(list, nm.iSubItem as usize),
        LVN_ITEMCHANGED => {
            let selection_changed = nm.uChanged & LVIF_STATE != 0 && (nm.uNewState ^ nm.uOldState) & LVIS_SELECTED != 0;
            if selection_changed && apps_view::on_selection_changed(list) {
                update_panel();
            }
        }
        _ => {}
    }
}

fn invalidate_canvas() {
    unsafe { InvalidateRect(CONTROLS.get().canvas, ptr::null(), 0) };
}

/// Asks the aggregator for a flush and re-reads the data for the chosen period.
fn refresh() {
    request_flush();
    reload();
}

/// Reads what the current view needs from the database and updates the panel and the visual.
fn reload() {
    let groups = DB.with_borrow(|db| {
        let db = db.as_ref()?;
        let start = db.period_start(PERIODS[PERIOD.get()].1).ok()?;
        match VIEW.get() {
            View::Keyboard => keyboard_view::reload(db, start).ok(),
            View::Mouse => mouse_view::reload(db, start).ok(),
            View::Activity => activity_view::reload(db, start).ok(),
            View::Apps => apps_view::reload(db, start, CONTROLS.get().apps_list).ok(),
        }
    });
    show_groups(groups);
    invalidate_canvas();
}

/// Only the panel, with the data already read (e.g. the selected key or the filter changed).
fn update_panel() {
    let groups = DB.with_borrow(|db| match VIEW.get() {
        View::Keyboard => db.as_ref().map(keyboard_view::panel),
        View::Mouse => Some(mouse_view::panel()),
        View::Activity => Some(activity_view::panel()),
        View::Apps => db.as_ref().map(apps_view::panel),
    });
    if groups.is_some() {
        show_groups(groups);
    }
}

fn show_groups(groups: Option<Vec<Group>>) {
    let groups = groups.unwrap_or_else(|| {
        vec![Group { title: "Error".into(), rows: vec![row("Database unavailable", String::new())] }]
    });
    let list = CONTROLS.get().panel_list;
    list::set_groups(list, &groups);
    // The scroll bar may have appeared or disappeared: refit the columns.
    list::fit_columns(list, 0.55);
}

fn on_canvas_mouse_move(x: i32, y: i32) {
    let changed = match VIEW.get() {
        View::Keyboard => keyboard_view::on_mouse_move(x, y),
        View::Mouse => mouse_view::on_mouse_move(x, y),
        View::Activity => activity_view::on_mouse_move(x, y),
        _ => false,
    };
    if changed {
        invalidate_canvas();
    }
}

fn on_canvas_mouse_leave() {
    let changed = match VIEW.get() {
        View::Keyboard => keyboard_view::on_mouse_leave(),
        View::Mouse => mouse_view::on_mouse_leave(),
        View::Activity => activity_view::on_mouse_leave(),
        _ => false,
    };
    if changed {
        invalidate_canvas();
    }
}

fn on_canvas_click(x: i32, y: i32) {
    if VIEW.get() == View::Keyboard && keyboard_view::on_click(x, y) {
        update_panel();
        invalidate_canvas();
    }
}

/// The latest data is still in the aggregator's memory; waits at most 0.5 s.
fn request_flush() {
    CONTEXT.with_borrow(|ctx| {
        let Some(ctx) = ctx else { return };
        let (ack_tx, ack_rx) = mpsc::channel();
        if ctx.tx.send(Msg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_millis(500));
        }
    });
}
