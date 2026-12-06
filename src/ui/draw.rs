//! Peças de desenho partilhadas pelas vistas com heatmap: texto, retângulos, legenda e
//! tooltip.

use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CreateFontW, DC_BRUSH, DC_PEN, DEFAULT_CHARSET, DRAW_TEXT_FORMAT, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DrawTextW, FillRect,
    GetStockObject, GetTextExtentPoint32W, HDC, HFONT, RoundRect, SelectObject, SetDCBrushColor,
    SetDCPenColor, SetTextColor,
};

use super::{heat, px};
use crate::win::wide;

pub fn create_font(height: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    unsafe {
        CreateFontW(
            -height.max(1),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            face.as_ptr(),
        )
    }
}

/// Uma linha de texto alinhada no retângulo (com "…" se não couber).
pub fn text(hdc: HDC, text: &str, rc: &RECT, align: DRAW_TEXT_FORMAT) {
    let text = wide(text);
    let mut rc = *rc;
    let flags = align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
    unsafe { DrawTextW(hdc, text.as_ptr(), -1, &mut rc, flags) };
}

pub fn text_size(hdc: HDC, text: &str) -> SIZE {
    let w: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE { cx: 0, cy: 0 };
    unsafe { GetTextExtentPoint32W(hdc, w.as_ptr(), w.len() as i32, &mut size) };
    size
}

pub fn fill(hdc: HDC, rc: &RECT, hex: u32) {
    unsafe {
        SetDCBrushColor(hdc, heat::rgb(hex));
        FillRect(hdc, rc, GetStockObject(DC_BRUSH));
    }
}

/// Valores por baixo da barra da escala.
pub struct LegendScale {
    pub left: String,
    pub mid: String,
    pub right: String,
    pub log: bool,
}

/// Legenda: amostra de "sem dados", a barra da escala com 3 etiquetas e o tipo de escala.
/// Sem escala (nada no período) mostra `empty` no lugar da barra. Usa a fonte já selecionada.
pub fn legend(hdc: HDC, x: i32, y: i32, none_label: &str, scale: Option<LegendScale>, empty: &str) {
    let mut x = x;
    let sw = px(12);
    let line = |left: i32, w: i32| RECT { left, top: y - px(4), right: left + w, bottom: y + sw + px(4) };
    unsafe { SetTextColor(hdc, heat::rgb(heat::TEXT_SECONDARY)) };

    fill(hdc, &RECT { left: x, top: y, right: x + sw, bottom: y + sw }, heat::ZERO);
    x += sw + px(6);
    let w = text_size(hdc, none_label).cx;
    text(hdc, none_label, &line(x, w), DT_LEFT);
    x += w + px(24);

    let Some(scale) = scale else {
        let w = text_size(hdc, empty).cx;
        text(hdc, empty, &line(x, w), DT_LEFT);
        return;
    };

    // Barra da escala, em degraus finos.
    let bar_w = px(220);
    let steps = 64;
    for i in 0..steps {
        let left = x + bar_w * i / steps;
        let right = x + bar_w * (i + 1) / steps;
        let t = i as f32 / (steps - 1) as f32;
        fill(hdc, &RECT { left, top: y, right, bottom: y + sw }, heat::color(t));
    }
    let text_h = text_size(hdc, "0").cy;
    let labels = RECT { left: x, top: y + sw + px(2), right: x + bar_w, bottom: y + sw + px(2) + text_h };
    text(hdc, &scale.left, &labels, DT_LEFT);
    text(hdc, &scale.mid, &labels, DT_CENTER);
    text(hdc, &scale.right, &labels, DT_RIGHT);

    let caption = if scale.log { "escala logarítmica" } else { "escala linear" };
    let x = x + bar_w + px(12);
    let w = text_size(hdc, caption).cx;
    text(hdc, caption, &line(x, w), DT_LEFT);
}

/// Caixa junto ao rato, abaixo e à direita, sem sair de `area`. Usa a fonte já selecionada.
pub fn tooltip(hdc: HDC, area: &RECT, mx: i32, my: i32, label: &str) {
    let size = text_size(hdc, label);
    let (w, h) = (size.cx + px(16), size.cy + px(10));
    let left = (mx + px(14)).min(area.right - w - px(2)).max(px(2));
    let top = if my + px(20) + h > area.bottom { my - h - px(8) } else { my + px(20) };
    let r = RECT { left, top, right: left + w, bottom: top + h };
    unsafe {
        let prev_brush = SelectObject(hdc, GetStockObject(DC_BRUSH));
        let prev_pen = SelectObject(hdc, GetStockObject(DC_PEN));
        SetDCBrushColor(hdc, heat::rgb(heat::SURFACE));
        SetDCPenColor(hdc, heat::rgb(heat::TEXT_SECONDARY));
        RoundRect(hdc, r.left, r.top, r.right, r.bottom, px(6), px(6));
        SelectObject(hdc, prev_pen);
        SelectObject(hdc, prev_brush);
        SetTextColor(hdc, heat::rgb(heat::TEXT_PRIMARY));
    }
    text(hdc, label, &r, DT_CENTER);
}
