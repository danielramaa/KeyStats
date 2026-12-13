//! ListView in report mode (tables of the Statistics panel and of the views).

use std::ptr;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    HDF_SORTDOWN, HDF_SORTUP, HDI_FORMAT, HDITEMW, HDM_GETITEMW, HDM_SETITEMW, LVCF_FMT, LVCF_TEXT,
    LVCF_WIDTH, LVCFMT_RIGHT, LVCOLUMNW, LVGF_GROUPID, LVGF_HEADER, LVGROUP, LVIF_GROUPID,
    LVIF_STATE, LVIF_TEXT, LVIS_FOCUSED, LVIS_SELECTED, LVITEMW, LVM_DELETEALLITEMS,
    LVM_ENABLEGROUPVIEW, LVM_ENSUREVISIBLE, LVM_GETHEADER, LVM_GETNEXTITEM, LVM_INSERTCOLUMNW,
    LVM_INSERTGROUP, LVM_INSERTITEMW, LVM_REMOVEALLGROUPS, LVM_SETCOLUMNWIDTH,
    LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMSTATE, LVM_SETITEMTEXTW, LVNI_SELECTED,
    LVS_EX_DOUBLEBUFFER, LVS_EX_FULLROWSELECT, LVS_NOSORTHEADER, LVS_REPORT, LVS_SHOWSELALWAYS,
    LVS_SINGLESEL, SetWindowTheme, WC_LISTVIEW,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GWL_STYLE, GetClientRect, GetWindowLongW, HMENU, SM_CXVSCROLL, SendMessageW,
    WM_SETREDRAW, WS_CHILD, WS_EX_CLIENTEDGE, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::win::wide;

/// Creates the list with these columns; `true` right-aligns the column (the first one is always
/// left-aligned, a ListView limitation). With `sortable`, the headers are clickable and
/// the window receives `LVN_COLUMNCLICK` with this `id`.
pub fn create(parent: HWND, id: usize, columns: &[(&str, bool)], sortable: bool) -> HWND {
    unsafe {
        let mut style = WS_CHILD | WS_VISIBLE | WS_TABSTOP | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS;
        if !sortable {
            style |= LVS_NOSORTHEADER;
        }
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
            id as HMENU,
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        );
        let ex = (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize;
        SendMessageW(list, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, ex);
        // Explorer look (modern selection and rows).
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

/// A group of rows with a title (e.g. "Most used keys").
pub struct Group {
    pub title: String,
    pub rows: Vec<Vec<String>>,
}

/// Two-column row.
pub fn row(name: &str, value: String) -> Vec<String> {
    vec![name.to_string(), value]
}

/// Replaces all groups and rows.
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

/// Replaces the rows of a list without groups.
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
        InvalidateRect(list, ptr::null(), 1);
    }
}

/// Selects the row (and scrolls it into view); `None` clears the selection.
pub fn select(list: HWND, index: Option<usize>) {
    let state = |item: usize, on: bool| {
        let lv = LVITEMW {
            mask: LVIF_STATE,
            state: if on { LVIS_SELECTED | LVIS_FOCUSED } else { 0 },
            stateMask: LVIS_SELECTED | LVIS_FOCUSED,
            ..unsafe { std::mem::zeroed() }
        };
        unsafe { SendMessageW(list, LVM_SETITEMSTATE, item, &lv as *const _ as isize) };
    };
    // -1 applies to all rows.
    state(usize::MAX, false);
    if let Some(i) = index {
        state(i, true);
        unsafe { SendMessageW(list, LVM_ENSUREVISIBLE, i, 0) };
    }
}

/// Selected row, if any.
pub fn selected(list: HWND) -> Option<usize> {
    let i = unsafe { SendMessageW(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize) };
    (i >= 0).then_some(i as usize)
}

/// Sort arrow on the header of column `column` (and removes it from the others).
pub fn set_sort_arrow(list: HWND, columns: usize, column: usize, descending: bool) {
    unsafe {
        let header = SendMessageW(list, LVM_GETHEADER, 0, 0) as HWND;
        for i in 0..columns {
            let mut item = HDITEMW { mask: HDI_FORMAT, ..std::mem::zeroed() };
            SendMessageW(header, HDM_GETITEMW, i, &mut item as *mut _ as isize);
            item.fmt &= !(HDF_SORTUP | HDF_SORTDOWN);
            if i == column {
                item.fmt |= if descending { HDF_SORTDOWN } else { HDF_SORTUP };
            }
            SendMessageW(header, HDM_SETITEMW, i, &item as *const _ as isize);
        }
    }
}

/// Column widths as fractions of the usable width (reserves the scroll bar).
pub fn fit_columns_weighted(list: HWND, weights: &[f32]) {
    let width = usable_width(list);
    let total: f32 = weights.iter().sum();
    let mut used = 0;
    for (i, w) in weights.iter().enumerate() {
        let cx = if i + 1 == weights.len() { width - used } else { (width as f32 * w / total) as i32 };
        unsafe { SendMessageW(list, LVM_SETCOLUMNWIDTH, i, cx.max(0) as isize) };
        used += cx;
    }
}

/// Width for the columns. Always reserves the space of the vertical scroll bar: it only
/// appears after the list is drawn, and without this the last column was cut off and a
/// horizontal bar appeared.
fn usable_width(list: HWND) -> i32 {
    unsafe {
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(list, &mut rc);
        let mut width = rc.right;
        if GetWindowLongW(list, GWL_STYLE) as u32 & WS_VSCROLL == 0 {
            width -= GetSystemMetricsForDpi(SM_CXVSCROLL, GetDpiForWindow(list));
        }
        width
    }
}

/// Gives the first column this fraction of the width and the rest to the second.
pub fn fit_columns(list: HWND, first_fraction: f32) {
    fit_columns_weighted(list, &[first_fraction, 1.0 - first_fraction]);
}
