//! Janela principal: botões de vista e período em cima, o visual à esquerda e o painel
//! Estatística à direita.
//!
//! A janela é criada quando se abre e destruída quando se fecha, para não gastar memória
//! enquanto a app está só na bandeja. A vista e o período escolhidos mantêm-se entre aberturas.
//! Tudo corre na thread da UI (a mesma da bandeja), por isso o estado vive em `thread_local`.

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
    HICON, HMENU, ICON_BIG, ICON_SMALL, IDC_ARROW, IsIconic, KillTimer, LoadCursorW, MINMAXINFO,
    CS_HREDRAW, CS_VREDRAW, MoveWindow, NONCLIENTMETRICSW, RegisterClassW, SM_CXICON, SM_CXSMICON,
    SPI_GETNONCLIENTMETRICS, SPI_GETWORKAREA, SystemParametersInfoW, SW_RESTORE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, WM_CLOSE, WM_COMMAND,
    WM_CREATE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_GETMINMAXINFO, WM_NCDESTROY, WM_NOTIFY, WM_SETFONT, WM_SETICON,
    WM_SIZE, WM_TIMER, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_GROUP, WS_OVERLAPPEDWINDOW,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::aggregator::Msg;
use crate::db::Db;
use crate::{icon, win};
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

    /// Para nomes de ficheiro (sem acentos nem espaços).
    fn slug(self) -> &'static str {
        match self {
            View::Keyboard => "teclado",
            View::Mouse => "rato",
            View::Activity => "atividade",
            View::Apps => "aplicacoes",
        }
    }

    /// Vistas com heatmap, onde a escala logarítmica faz sentido.
    fn has_heatmap(self) -> bool {
        matches!(self, View::Keyboard | View::Mouse)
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
    buttons_label: HWND,
    buttons: HWND,
    log_scale: HWND,
    period_label: HWND,
    period: HWND,
    canvas: HWND,
    /// Lista das aplicações: ocupa o lugar da área do visual na vista Aplicações.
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
    /// (pequeno, grande) da janela; destruídos em WM_NCDESTROY.
    static ICONS: Cell<(HICON, HICON)> = const { Cell::new((ptr::null_mut(), ptr::null_mut())) };
    /// Ligação de leitura, aberta só enquanto a janela existe.
    static DB: RefCell<Option<Db>> = const { RefCell::new(None) };
    // Mantêm-se entre aberturas da janela.
    static VIEW: Cell<View> = const { Cell::new(View::Keyboard) };
    static PERIOD: Cell<usize> = const { Cell::new(0) };
    static LOG_SCALE: Cell<bool> = const { Cell::new(true) };
}

/// Píxeis a 96 DPI → píxeis ao DPI da janela.
fn px(v: i32) -> i32 {
    scale(v, DPI.get())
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
        // Grande o suficiente para o teclado ter números dentro das teclas, mas sem passar
        // de 90 % da área de trabalho.
        let mut work: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as *mut _, 0);
        let width = scale(1240, dpi).min((work.right - work.left) * 9 / 10);
        let height = scale(720, dpi).min((work.bottom - work.top) * 9 / 10);
        let class = win::wide(CLASS);
        let title = win::wide("KeyStats");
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
            win::message_box("Não foi possível abrir a janela do KeyStats.", true);
            return;
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
    }
}

thread_local! {
    /// Diálogos modais abertos (guardar, MessageBox). Destruir as janelas a meio de um deles
    /// crashava a app (o diálogo de guardar corre dentro do WM_COMMAND da janela principal).
    static MODAL_DEPTH: Cell<u32> = const { Cell::new(0) };
    /// Pediram para sair com um diálogo aberto: sai quando ele fechar.
    static QUIT_PENDING: Cell<bool> = const { Cell::new(false) };
}

/// Corre um diálogo modal. Se pedirem para sair entretanto, a saída fica para quando fechar.
fn modal<T>(dialog: impl FnOnce() -> T) -> T {
    MODAL_DEPTH.set(MODAL_DEPTH.get() + 1);
    let result = dialog();
    MODAL_DEPTH.set(MODAL_DEPTH.get() - 1);
    if MODAL_DEPTH.get() == 0 && QUIT_PENDING.replace(false) {
        crate::tray::request_quit();
    }
    result
}

/// A bandeja pergunta antes de sair. `false` se há um diálogo aberto: nesse caso a app sai
/// sozinha quando ele fechar.
pub fn can_quit_now() -> bool {
    if MODAL_DEPTH.get() > 0 {
        QUIT_PENDING.set(true);
        return false;
    }
    true
}

/// Janela de opções, se estiver aberta (para o `IsDialogMessageW` do loop de mensagens).
pub fn options_window() -> HWND {
    options::window()
}

/// Abre as opções, por cima da janela principal se estiver aberta.
pub fn open_options() {
    options::open(main_window());
}

/// Os dados mudaram por fora (ex.: foram apagados): volta a ler se a janela estiver aberta.
fn data_changed() {
    if !main_window().is_null() {
        refresh();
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
            // Redesenha o fundo inteiro ao redimensionar; sem isto ficavam restos dos
            // controlos nas posições antigas ao encolher a janela.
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
            // Largura mínima para a barra de cima caber sem sobreposições.
            let dpi = DPI.get();
            mmi.ptMinTrackSize = POINT { x: scale(1040, dpi), y: scale(480, dpi) };
            0
        }
        WM_DISPLAYCHANGE => {
            // Monitor ligado, desligado ou com outra resolução: os contornos mudaram.
            if VIEW.get() == View::Mouse {
                reload();
            }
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
        // Filtro de botões (só na vista Rato).
        c.buttons_label = child(hwnd, hinstance, "STATIC", "Botões:", SS_RIGHT | SS_CENTERIMAGE, 0);
        let combo_style = WS_TABSTOP | WS_GROUP | WS_VSCROLL | CBS_DROPDOWNLIST as u32;
        c.buttons = child(hwnd, hinstance, "COMBOBOX", "", combo_style, ID_BUTTONS);
        for (label, _) in mouse_view::FILTERS {
            let text = win::wide(label);
            SendMessageW(c.buttons, CB_ADDSTRING, 0, text.as_ptr() as isize);
        }
        SendMessageW(c.buttons, CB_SETCURSEL, mouse_view::filter(), 0);

        let check_style = WS_TABSTOP | WS_GROUP | BS_AUTOCHECKBOX as u32;
        c.log_scale = child(hwnd, hinstance, "BUTTON", "Escala logarítmica", check_style, ID_LOG_SCALE);
        let checked = if LOG_SCALE.get() { BST_CHECKED } else { 0 };
        SendMessageW(c.log_scale, BM_SETCHECK, checked as usize, 0);
        c.period_label = child(hwnd, hinstance, "STATIC", "Período:", SS_RIGHT | SS_CENTERIMAGE, 0);
        c.period = child(hwnd, hinstance, "COMBOBOX", "", combo_style, ID_PERIOD);
        for (label, _) in PERIODS {
            let text = win::wide(label);
            SendMessageW(c.period, CB_ADDSTRING, 0, text.as_ptr() as isize);
        }
        SendMessageW(c.period, CB_SETCURSEL, PERIOD.get(), 0);

        c.canvas = canvas::create(hwnd, hinstance);
        // Título simples em vez de uma moldura (groupbox): a moldura não pinta o interior e
        // deixava restos ao redimensionar.
        c.panel_title = child(hwnd, hinstance, "STATIC", "Estatística", SS_CENTERIMAGE, 0);
        c.panel_list = list::create(hwnd, 0, &[("Métrica", false), ("Valor", true)], false);
        c.apps_list = list::create(hwnd, ID_APPS, &apps_view::COLUMNS, true);
        let button = WS_TABSTOP | WS_GROUP | BS_PUSHBUTTON as u32;
        c.export = child(hwnd, hinstance, "BUTTON", "Exportar CSV…", button, ID_EXPORT);
        c.options = child(hwnd, hinstance, "BUTTON", "Opções…", WS_TABSTOP | BS_PUSHBUTTON as u32, ID_OPTIONS);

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

/// Fonte de mensagens do sistema (Segoe UI) ao DPI atual, aplicada a todos os controlos.
/// Fonte de mensagens do sistema (Segoe UI) a este DPI. Quem a cria apaga-a.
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

        // O combo tem altura fixa (depende da fonte); a altura dada é a da lista aberta.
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

        // Painel de largura fixa à direita; o visual fica com o resto.
        let top = margin + bar_h + margin;
        let content_h = (h - top - margin).max(0);
        let panel_w = s(300);
        let panel_x = w - margin - panel_w;
        let title_h = s(22);
        MoveWindow(c.panel_title, panel_x, top, panel_w, title_h, 1);
        // Lista do painel e, por baixo, "Exportar CSV…" e "Opções…" lado a lado.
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
        // Só se lê dentro do empréstimo; o diálogo de guardar abre depois (ver export::prepare).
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

/// Controlos que só fazem sentido nalgumas vistas.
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

/// Notificações da lista das aplicações: ordenar pela coluna e mudar a seleção.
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

/// Pede um flush ao agregador e volta a ler os dados do período escolhido.
fn refresh() {
    request_flush();
    reload();
}

/// Lê da base de dados o que a vista atual precisa e atualiza o painel e o visual.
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

/// Só o painel, com os dados já lidos (ex.: mudou a tecla selecionada ou o filtro).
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
        vec![Group { title: "Erro".into(), rows: vec![row("Base de dados indisponível", String::new())] }]
    });
    let list = CONTROLS.get().panel_list;
    list::set_groups(list, &groups);
    // A barra de scroll pode ter aparecido ou desaparecido: reajusta as colunas.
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
