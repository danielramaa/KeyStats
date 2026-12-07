//! Janela de opções: arranque com o Windows, input gerado por programas, lista de exclusão e
//! apagar os dados. As alterações aplicam-se logo, sem reiniciar a app.
//!
//! Comporta-se como um diálogo: enquanto está aberta, a janela principal fica desativada, e
//! Tab, Enter e Esc funcionam graças ao `IsDialogMessageW` do loop de mensagens.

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
use crate::{autostart, hooks, win};

const CLASS: &str = "KeyStatsOptions";
const ID_AUTOSTART: usize = 201;
const ID_INJECTED: usize = 202;
const ID_DELETE: usize = 204;
/// Caminho comprido termina com "…" no meio em vez de cortado no fim.
const SS_PATHELLIPSIS: u32 = 0x8000;

#[derive(Clone, Copy)]
struct Controls {
    autostart: HWND,
    injected: HWND,
    excluded: HWND,
    data_label: HWND,
}

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
    /// Janela que fica desativada enquanto as opções estão abertas.
    static OWNER: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
    static CONTROLS: Cell<Option<Controls>> = const { Cell::new(None) };
    static FONT: Cell<HFONT> = const { Cell::new(ptr::null_mut()) };
    /// Ligação própria: as opções podem abrir sem a janela principal.
    static DB: RefCell<Option<Db>> = const { RefCell::new(None) };
}

pub fn window() -> HWND {
    WINDOW.get()
}

/// Abre as opções (ou traz para a frente as que já estão abertas).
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
        let (class, title) = (win::wide(CLASS), win::wide("Opções do KeyStats"));
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class.as_ptr(),
            title.as_ptr(),
            WS_CAPTION | WS_SYSMENU,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            scale(560, dpi),
            scale(470, dpi),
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
                // Reativar antes de a janela desaparecer, para o foco voltar para a principal.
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
        let autostart = control(hwnd, "BUTTON", "Arrancar com o Windows", check | WS_GROUP, 0, ID_AUTOSTART, (m, m, w, s(24)));
        let injected = control(
            hwnd,
            "BUTTON",
            "Contar também input gerado por programas (AutoHotkey, SendInput…)",
            check,
            0,
            ID_INJECTED,
            (m, m + s(28), w, s(24)),
        );
        let label = control(
            hwnd,
            "STATIC",
            "Aplicações excluídas: enquanto uma destas está em foco, as teclas não contam \
             (os cliques e o tempo sim). Uma por linha, só o nome do .exe.",
            0,
            0,
            0,
            (m, m + s(68), w, s(36)),
        );
        let edit_style = WS_TABSTOP | WS_GROUP | WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
        let excluded = control(hwnd, "EDIT", "", edit_style, WS_EX_CLIENTEDGE, 0, (m, m + s(108), w, s(140)));
        let data_label = control(hwnd, "STATIC", "", SS_PATHELLIPSIS, 0, 0, (m, m + s(262), w, s(20)));
        let delete = control(
            hwnd,
            "BUTTON",
            "Apagar todos os dados…",
            WS_TABSTOP | BS_PUSHBUTTON as u32,
            0,
            ID_DELETE,
            (m, m + s(288), s(200), s(30)),
        );
        let bottom = m + s(350);
        let ok_style = WS_TABSTOP | WS_GROUP | BS_DEFPUSHBUTTON as u32;
        let ok = control(hwnd, "BUTTON", "OK", ok_style, 0, IDOK as usize, (m + w - s(208), bottom, s(100), s(30)));
        let cancel_style = WS_TABSTOP | BS_PUSHBUTTON as u32;
        let cancel = control(hwnd, "BUTTON", "Cancelar", cancel_style, 0, IDCANCEL as usize, (m + w - s(100), bottom, s(100), s(30)));

        let font = message_font(dpi);
        for c in [autostart, injected, label, excluded, data_label, delete, ok, cancel] {
            SendMessageW(c, WM_SETFONT, font as usize, 1);
        }
        FONT.set(font);

        let set_check = |c: HWND, on: bool| SendMessageW(c, BM_SETCHECK, if on { BST_CHECKED as usize } else { 0 }, 0);
        set_check(autostart, autostart::is_enabled(autostart::VALUE_NAME));
        set_check(injected, hooks::count_injected());
        let apps = DB.with_borrow(|db| db.as_ref().map(Db::excluded_apps).unwrap_or_default());
        let text = win::wide(&apps.join("\r\n"));
        SetWindowTextW(excluded, text.as_ptr());

        CONTROLS.set(Some(Controls { autostart, injected, excluded, data_label }));
    }
    update_data_label(db_path.as_deref());
}

/// "Dados: C:\…\stats.db (1,2 MB)", contando também o ficheiro WAL.
fn update_data_label(path: Option<&Path>) {
    let Some(c) = CONTROLS.get() else { return };
    let text = match path {
        Some(p) => {
            let size: u64 = ["", "-wal"]
                .iter()
                .filter_map(|ext| std::fs::metadata(format!("{}{ext}", p.display())).ok())
                .map(|m| m.len())
                .sum();
            let mb = format!("{:.1}", size as f64 / 1_000_000.0).replace('.', ",");
            format!("Dados: {} ({mb} MB)", p.display())
        }
        None => "Dados: base de dados indisponível".into(),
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

/// Guarda e aplica as opções. Devolve `false` se algo falhou (a janela fica aberta).
fn save(hwnd: HWND) -> bool {
    let Some(c) = CONTROLS.get() else { return true };
    let apps = parse_app_list(&text_of(c.excluded));
    let injected = is_checked(c.injected);

    let saved = DB.with_borrow(|db| -> Result<(), String> {
        let db = db.as_ref().ok_or("a base de dados não está aberta")?;
        db.set_excluded_apps(&apps).map_err(|e| e.to_string())?;
        db.set_count_injected(injected).map_err(|e| e.to_string())
    });
    if let Err(e) = saved {
        message(hwnd, &format!("Não foi possível guardar as opções: {e}"), MB_OK | MB_ICONERROR);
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
        message(hwnd, &format!("Não foi possível alterar o arranque automático: {e}"), MB_OK | MB_ICONERROR);
        return false;
    }
    true
}

fn delete_all(hwnd: HWND) {
    let question = "Apagar todas as estatísticas recolhidas?\n\n\
                    As opções ficam como estão. Isto não pode ser desfeito.";
    if message(hwnd, question, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES {
        return;
    }
    // Quem apaga é o agregador: é ele que escreve, e assim limpa também o que tem em memória.
    let result = CONTEXT.with_borrow(|ctx| -> Result<(), String> {
        let ctx = ctx.as_ref().ok_or("a app ainda não está pronta")?;
        let (ack_tx, ack_rx) = mpsc::channel();
        ctx.tx.send(Msg::DeleteAll(ack_tx)).map_err(|_| "a recolha já terminou")?;
        ack_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| "o agregador não respondeu")?
    });
    match result {
        Ok(()) => {
            message(hwnd, "Os dados foram apagados.", MB_OK | MB_ICONINFORMATION);
            let path = CONTEXT.with_borrow(|c| c.as_ref().map(|c| c.db_path.clone()));
            update_data_label(path.as_deref());
            super::data_changed();
        }
        Err(e) => {
            message(hwnd, &format!("Não foi possível apagar os dados: {e}"), MB_OK | MB_ICONERROR);
        }
    }
}
