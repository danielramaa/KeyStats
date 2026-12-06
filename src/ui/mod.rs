//! Janela principal: botões de vista e período em cima, o visual à esquerda e o painel
//! Estatística à direita.
//!
//! A janela é criada quando se abre e destruída quando se fecha, para não gastar memória
//! enquanto a app está só na bandeja. A vista e o período escolhidos mantêm-se entre aberturas.
//! Tudo corre na thread da UI (a mesma da bandeja), por isso o estado vive em `thread_local`.

mod canvas;
mod format;
mod list;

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
    InitCommonControlsEx,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BM_SETCHECK, BN_CLICKED, BS_AUTORADIOBUTTON, BS_GROUPBOX, BS_PUSHLIKE, CB_ADDSTRING,
    CB_GETCURSEL, CB_SETCURSEL, CBN_SELCHANGE, CBS_DROPDOWNLIST, CW_USEDEFAULT, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyWindow, GetClientRect, GetSystemMetrics, GetWindowRect,
    HICON, HMENU, ICON_BIG, ICON_SMALL, IDC_ARROW, IsIconic, KillTimer, LoadCursorW, MINMAXINFO,
    MoveWindow, NONCLIENTMETRICSW, RegisterClassW, SM_CXICON, SM_CXSMICON,
    SPI_GETNONCLIENTMETRICS, SW_RESTORE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, WM_CLOSE, WM_COMMAND,
    WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_GETMINMAXINFO, WM_NCDESTROY, WM_SETFONT, WM_SETICON,
    WM_SIZE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_GROUP, WS_OVERLAPPEDWINDOW,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::aggregator::Msg;
use crate::db::{Db, Summary};
use crate::{icon, win};

const CLASS: &str = "KeyStatsMain";
const SS_RIGHT: u32 = 0x2;
const SS_CENTERIMAGE: u32 = 0x200;

const ID_VIEW_FIRST: usize = 100;
const ID_PERIOD: usize = 110;
const REFRESH_TIMER: usize = 1;
/// Enquanto a janela está aberta, os números atualizam-se sozinhos.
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
            View::Keyboard => "Teclado",
            View::Mouse => "Rato",
            View::Activity => "Atividade",
            View::Apps => "Aplicações",
        }
    }
}

/// (texto do combo, dias para trás a partir de hoje; `None` = sempre)
const PERIODS: [(&str, Option<u32>); 4] =
    [("Hoje", Some(0)), ("7 dias", Some(6)), ("30 dias", Some(29)), ("Sempre", None)];

/// O que a janela precisa do resto da app.
pub struct Context {
    pub db_path: PathBuf,
    pub tx: Sender<Msg>,
}

#[derive(Clone, Copy)]
struct Controls {
    main: HWND,
    views: [HWND; 4],
    period_label: HWND,
    period: HWND,
    canvas: HWND,
    panel_box: HWND,
    panel_list: HWND,
}

impl Controls {
    const NONE: Controls = Controls {
        main: ptr::null_mut(),
        views: [ptr::null_mut(); 4],
        period_label: ptr::null_mut(),
        period: ptr::null_mut(),
        canvas: ptr::null_mut(),
        panel_box: ptr::null_mut(),
        panel_list: ptr::null_mut(),
    };

    fn children(&self) -> impl Iterator<Item = HWND> {
        let fixed = [self.period_label, self.period, self.canvas, self.panel_box, self.panel_list];
        self.views.into_iter().chain(fixed)
    }
}

thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    static CONTROLS: Cell<Controls> = const { Cell::new(Controls::NONE) };
    static FONT: Cell<HFONT> = const { Cell::new(ptr::null_mut()) };
    static DPI: Cell<u32> = const { Cell::new(96) };
    /// (pequeno, grande) da janela; destruídos em WM_NCDESTROY.
    static ICONS: Cell<(HICON, HICON)> = const { Cell::new((ptr::null_mut(), ptr::null_mut())) };
    /// Ligação de leitura, aberta só enquanto a janela existe.
    static DB: RefCell<Option<Db>> = const { RefCell::new(None) };
    // Mantêm-se entre aberturas da janela.
    static VIEW: Cell<View> = const { Cell::new(View::Keyboard) };
    static PERIOD: Cell<usize> = const { Cell::new(0) };
}

/// Chamado uma vez pela bandeja, na thread da UI.
pub fn init(context: Context) {
    CONTEXT.set(Some(context));
}

/// Janela principal, se estiver aberta (para o `IsDialogMessageW` do loop de mensagens).
pub fn main_window() -> HWND {
    CONTROLS.get().main
}

/// Abre a janela, ou traz para a frente a que já está aberta.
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
        let class = win::wide(CLASS);
        let title = win::wide("KeyStats");
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            scale(1000, dpi),
            scale(620, dpi),
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            win::message_box("Não foi possível abrir a janela do KeyStats.", true);
            return;
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
    }
}

/// Fecha a janela se estiver aberta (ao sair da app).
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
            let dpi = DPI.get();
            mmi.ptMinTrackSize = POINT { x: scale(760, dpi), y: scale(460, dpi) };
            0
        }
        WM_DPICHANGED => {
            // A janela passou para um monitor com outra escala.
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
            // Última mensagem: os ícones já não estão em uso.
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
            // O primeiro botão abre o grupo; as setas passam entre eles.
            let group = if i == 0 { WS_GROUP } else { 0 };
            let style = WS_TABSTOP | group | (BS_AUTORADIOBUTTON | BS_PUSHLIKE) as u32;
            c.views[i] = child(hwnd, hinstance, "BUTTON", view.label(), style, ID_VIEW_FIRST + i);
        }
        c.period_label = child(hwnd, hinstance, "STATIC", "Período:", SS_RIGHT | SS_CENTERIMAGE, 0);
        let combo_style = WS_TABSTOP | WS_GROUP | WS_VSCROLL | CBS_DROPDOWNLIST as u32;
        c.period = child(hwnd, hinstance, "COMBOBOX", "", combo_style, ID_PERIOD);
        for (label, _) in PERIODS {
            let text = win::wide(label);
            SendMessageW(c.period, CB_ADDSTRING, 0, text.as_ptr() as isize);
        }
        SendMessageW(c.period, CB_SETCURSEL, PERIOD.get(), 0);

        c.canvas = canvas::create(hwnd, hinstance);
        c.panel_box = child(hwnd, hinstance, "BUTTON", "Estatística", BS_GROUPBOX as u32, 0);
        c.panel_list = list::create(hwnd, &[("Métrica", false), ("Valor", true)]);

        let current = View::ALL.iter().position(|v| *v == VIEW.get()).unwrap_or(0);
        SendMessageW(c.views[current], BM_SETCHECK, BST_CHECKED as usize, 0);
        CONTROLS.set(c);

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

/// Fonte de mensagens do sistema (Segoe UI) ao DPI atual, aplicada a todos os controlos.
fn apply_font() {
    unsafe {
        let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
        ncm.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            ncm.cbSize,
            &mut ncm as *mut _ as *mut _,
            0,
            DPI.get(),
        );
        let font = CreateFontIndirectW(&ncm.lfMessageFont);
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

        // O combo tem altura fixa (depende da fonte); a altura dada é a da lista aberta.
        let combo_w = s(130);
        let combo_x = w - margin - combo_w;
        let mut combo_rc: RECT = std::mem::zeroed();
        GetWindowRect(c.period, &mut combo_rc);
        let combo_h = combo_rc.bottom - combo_rc.top;
        MoveWindow(c.period, combo_x, margin + (bar_h - combo_h) / 2, combo_w, s(200), 1);
        let label_w = s(70);
        MoveWindow(c.period_label, combo_x - gap - label_w, margin, label_w, bar_h, 1);

        // Painel de largura fixa à direita; o visual fica com o resto.
        let top = margin + bar_h + margin;
        let content_h = (h - top - margin).max(0);
        let panel_w = s(300);
        let panel_x = w - margin - panel_w;
        MoveWindow(c.panel_box, panel_x, top, panel_w, content_h, 1);
        MoveWindow(
            c.panel_list,
            panel_x + s(10),
            top + s(24),
            panel_w - s(20),
            (content_h - s(34)).max(0),
            1,
        );
        MoveWindow(c.canvas, margin, top, (panel_x - 2 * margin).max(0), content_h, 1);
        list::fit_columns(c.panel_list, 0.55);
    }
}

fn on_command(id: usize, code: u32) {
    let c = CONTROLS.get();
    if (ID_VIEW_FIRST..ID_VIEW_FIRST + View::ALL.len()).contains(&id) && code == BN_CLICKED {
        VIEW.set(View::ALL[id - ID_VIEW_FIRST]);
        unsafe { InvalidateRect(c.canvas, ptr::null(), 0) };
    } else if id == ID_PERIOD && code == CBN_SELCHANGE {
        let sel = unsafe { SendMessageW(c.period, CB_GETCURSEL, 0, 0) };
        if (0..PERIODS.len() as isize).contains(&sel) {
            PERIOD.set(sel as usize);
            refresh();
        }
    }
}

/// Pede um flush ao agregador e volta a ler os números do período escolhido.
fn refresh() {
    request_flush();
    let rows = DB.with_borrow(|db| {
        let db = db.as_ref()?;
        let start = db.period_start(PERIODS[PERIOD.get()].1).ok()?;
        db.summary(start).ok().map(|s| summary_rows(&s))
    });
    let rows = rows.unwrap_or_else(|| vec![vec!["Erro".into(), "base de dados indisponível".into()]]);
    let c = CONTROLS.get();
    list::set_rows(c.panel_list, &rows);
    unsafe { InvalidateRect(c.canvas, ptr::null(), 0) };
}

/// Os dados mais recentes ainda estão em memória no agregador; espera no máximo 0,5 s.
fn request_flush() {
    CONTEXT.with_borrow(|ctx| {
        let Some(ctx) = ctx else { return };
        let (ack_tx, ack_rx) = mpsc::channel();
        if ctx.tx.send(Msg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_millis(500));
        }
    });
}

fn summary_rows(s: &Summary) -> Vec<Vec<String>> {
    let row = |name: &str, value: String| vec![name.to_string(), value];
    vec![
        row("Teclas", format::int(s.keys)),
        row("Caracteres", format::int(s.chars)),
        row(
            "Backspace",
            format!("{} ({})", format::int(s.backspaces), format::percent(s.backspaces, s.keys)),
        ),
        row("Cliques", format::int(s.clicks)),
        row("Scroll (cliques de roda)", format::int(s.scroll_ticks.round() as i64)),
        row("Distância do rato", format!("{} px", format::int(s.distance_px.round() as i64))),
        row("Tempo ativo", format::duration(s.active_ms)),
    ]
}
