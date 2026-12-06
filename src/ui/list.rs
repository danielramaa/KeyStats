//! ListView em modo relatório (tabelas do painel Estatística e das vistas).

use std::ptr;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LVCF_FMT, LVCF_TEXT, LVCF_WIDTH, LVCFMT_RIGHT, LVCOLUMNW, LVGF_GROUPID, LVGF_HEADER, LVGROUP,
    LVIF_GROUPID, LVIF_TEXT, LVITEMW, LVM_DELETEALLITEMS, LVM_ENABLEGROUPVIEW, LVM_INSERTCOLUMNW,
    LVM_INSERTGROUP, LVM_INSERTITEMW, LVM_REMOVEALLGROUPS, LVM_SETCOLUMNWIDTH,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMTEXTW, LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT,
    LVS_NOSORTHEADER, LVS_REPORT, LVS_SINGLESEL, SetWindowTheme, WC_LISTVIEW,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GWL_STYLE, GetClientRect, GetWindowLongW, SM_CXVSCROLL, SendMessageW,
    WM_SETREDRAW, WS_CHILD, WS_EX_CLIENTEDGE, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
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

/// Um grupo de linhas com título (ex.: "Teclas mais usadas").
pub struct Group {
    pub title: String,
    pub rows: Vec<Vec<String>>,
}

/// Linha de duas colunas.
pub fn row(name: &str, value: String) -> Vec<String> {
    vec![name.to_string(), value]
}

/// Substitui todos os grupos e linhas.
pub fn set_groups(list: HWND, groups: &[Group]) {
    unsafe {
        SendMessageW(list, WM_SETREDRAW, 0, 0);
        SendMessageW(list, LVM_DELETEALLITEMS, 0, 0);
        SendMessageW(list, LVM_REMOVEALLGROUPS, 0, 0);
        SendMessageW(list, LVM_ENABLEGROUPVIEW, 1, 0);

        let mut index = 0;
        for (group_id, group) in groups.iter().enumerate() {
            let mut title = wide(&group.title);
            let header = LVGROUP {
                cbSize: std::mem::size_of::<LVGROUP>() as u32,
                mask: LVGF_HEADER | LVGF_GROUPID,
                pszHeader: title.as_mut_ptr(),
                iGroupId: group_id as i32,
                ..std::mem::zeroed()
            };
            SendMessageW(list, LVM_INSERTGROUP, usize::MAX, &header as *const _ as isize);

            for row in &group.rows {
                for (j, cell) in row.iter().enumerate() {
                    let mut text = wide(cell);
                    let item = LVITEMW {
                        mask: LVIF_TEXT | if j == 0 { LVIF_GROUPID } else { 0 },
                        iItem: index,
                        iSubItem: j as i32,
                        pszText: text.as_mut_ptr(),
                        iGroupId: group_id as i32,
                        ..std::mem::zeroed()
                    };
                    let msg = if j == 0 { LVM_INSERTITEMW } else { LVM_SETITEMTEXTW };
                    SendMessageW(list, msg, index as usize, &item as *const _ as isize);
                }
                index += 1;
            }
        }
        SendMessageW(list, WM_SETREDRAW, 1, 0);
        InvalidateRect(list, ptr::null(), 1);
    }
}

/// Dá à primeira coluna esta fração da largura e o resto à segunda.
///
/// Reserva sempre o espaço da barra de scroll vertical: ela só aparece depois de a lista ser
/// desenhada, e sem isto a última coluna ficava cortada e aparecia uma barra horizontal.
pub fn fit_columns(list: HWND, first_fraction: f32) {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(list, &mut rc);
        let mut width = rc.right;
        if GetWindowLongW(list, GWL_STYLE) as u32 & WS_VSCROLL == 0 {
            width -= GetSystemMetricsForDpi(SM_CXVSCROLL, GetDpiForWindow(list));
        }
        let first = (width as f32 * first_fraction) as i32;
        SendMessageW(list, LVM_SETCOLUMNWIDTH, 0, first as isize);
        SendMessageW(list, LVM_SETCOLUMNWIDTH, 1, (width - first).max(0) as isize);
    }
}
