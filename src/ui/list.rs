//! ListView em modo relatório (tabelas do painel Estatística e das vistas).

use std::ptr;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_RIGHT, LVCOLUMNW, LVIF_TEXT, LVITEMW,
    LVM_DELETEALLITEMS, LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMTEXTW, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT,
    LVS_NOSORTHEADER, LVS_REPORT, LVS_SINGLESEL, LVSCW_AUTOSIZE_USEHEADER, SetWindowTheme,
    WC_LISTVIEW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetClientRect, SendMessageW, WM_SETREDRAW, WS_CHILD, WS_EX_CLIENTEDGE,
    WS_TABSTOP, WS_VISIBLE,
};

use crate::win::wide;

/// Cria a lista com estas colunas; `true` alinha a coluna à direita (a primeira fica sempre
/// à esquerda, é uma limitação da ListView).
pub fn create(parent: HWND, columns: &[(&str, bool)]) -> HWND {
    unsafe {
        let style = WS_CHILD | WS_VISIBLE | WS_TABSTOP | LVS_REPORT | LVS_SINGLESEL | LVS_NOSORTHEADER;
        let list = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            WC_LISTVIEW,
            ptr::null(),
            style,
            0,
            0,
            0,
            0,
            parent,
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        );
        let ex = (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize;
        SendMessageW(list, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, ex);
        // Aspeto do Explorador (seleção e linhas modernas).
        let explorer = wide("Explorer");
        SetWindowTheme(list, explorer.as_ptr(), ptr::null());

        for (i, (title, right)) in columns.iter().enumerate() {
            let mut text = wide(title);
            let col = LVCOLUMNW {
                mask: LVCF_TEXT | LVCF_WIDTH | LVCF_FMT,
                fmt: if *right { LVCFMT_RIGHT } else { 0 },
                cx: 100,
                pszText: text.as_mut_ptr(),
                ..std::mem::zeroed()
            };
            SendMessageW(list, LVM_INSERTCOLUMNW, i, &col as *const _ as isize);
        }
        list
    }
}

/// Substitui todas as linhas.
pub fn set_rows(list: HWND, rows: &[Vec<String>]) {
    unsafe {
        SendMessageW(list, WM_SETREDRAW, 0, 0);
        SendMessageW(list, LVM_DELETEALLITEMS, 0, 0);
        for (i, row) in rows.iter().enumerate() {
            for (j, cell) in row.iter().enumerate() {
                let mut text = wide(cell);
                let item = LVITEMW {
                    mask: LVIF_TEXT,
                    iItem: i as i32,
                    iSubItem: j as i32,
                    pszText: text.as_mut_ptr(),
                    ..std::mem::zeroed()
                };
                let msg = if j == 0 { LVM_INSERTITEMW } else { LVM_SETITEMTEXTW };
                SendMessageW(list, msg, i, &item as *const _ as isize);
            }
        }
        SendMessageW(list, WM_SETREDRAW, 1, 0);
    }
}

/// Dá à primeira coluna esta fração da largura e o resto à última.
pub fn fit_columns(list: HWND, first_fraction: f32) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(list, &mut rc);
        let first = (rc.right as f32 * first_fraction) as isize;
        SendMessageW(list, LVM_SETCOLUMNWIDTH, 0, first);
        SendMessageW(list, LVM_SETCOLUMNWIDTH, 1, LVSCW_AUTOSIZE_USEHEADER as isize);
    }
}
