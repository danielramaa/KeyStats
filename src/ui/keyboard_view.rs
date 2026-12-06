//! Vista Teclado: heatmap do teclado PT-PT (com legenda e tooltip) e as linhas do painel
//! (tecla selecionada, resumo, teclas e atalhos mais usados).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use windows_sys::Win32::Foundation::{POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CreateFontW, CreatePen, DC_BRUSH, DC_PEN, DEFAULT_CHARSET, DRAW_TEXT_FORMAT,
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, FW_NORMAL, FillRect, GetStockObject,
    GetTextExtentPoint32W, HDC, HFONT, HGDIOBJ, NULL_BRUSH, NULL_PEN, PS_SOLID, Polygon, RoundRect,
    SelectObject, SetBkMode, SetDCBrushColor, SetDCPenColor, SetTextColor, TRANSPARENT,
};

use super::layout_pt::{self, HEIGHT, ISO_ENTER, ISO_ENTER_NOTCH, Key, WIDTH};
use super::list::{Group, row};
use super::{format, heat, px};
use crate::db::{Db, PeriodStart, Typing};
use crate::keys;
use crate::win::wide;

/// Um minuto conta como "a escrever" com pelo menos 25 caracteres (5 palavras).
const TYPING_MINUTE_CHARS: i64 = 25;
const CHARS_PER_WORD: f64 = 5.0;
const TOP_N: usize = 10;

#[derive(Default)]
struct Data {
    start: Option<PeriodStart>,
    /// Do mais usado para o menos usado.
    ranked: Vec<(u16, i64)>,
    counts: HashMap<u16, i64>,
    total: i64,
    max: i64,
    shortcuts: Vec<(String, i64)>,
    typing: Typing,
}

/// Onde o teclado ficou no último desenho, para saber que tecla está debaixo do rato.
#[derive(Clone, Copy)]
struct Geometry {
    x0: f32,
    y0: f32,
    unit: f32,
}

thread_local! {
    static DATA: RefCell<Data> = RefCell::new(Data::default());
    static GEOMETRY: Cell<Option<Geometry>> = const { Cell::new(None) };
    static SELECTED: Cell<Option<u16>> = const { Cell::new(None) };
    /// Tecla debaixo do rato e a posição do rato (para o tooltip).
    static HOVER: Cell<Option<(u16, i32, i32)>> = const { Cell::new(None) };
}

/// Nome curto da tecla: o do desenho do teclado, senão o do Windows.
pub fn label(key: u16) -> String {
    layout_pt::find(key).map_or_else(|| keys::key_name(key), |k| k.label.to_string())
}

/// Lê os dados do período e devolve o painel.
pub fn reload(db: &Db, start: PeriodStart) -> rusqlite::Result<Vec<Group>> {
    let ranked = db.key_totals(start)?;
    let data = Data {
        start: Some(start),
        counts: ranked.iter().copied().collect(),
        total: ranked.iter().map(|(_, n)| n).sum(),
        max: ranked.first().map_or(0, |(_, n)| *n),
        shortcuts: db.top_shortcuts(start, TOP_N)?,
        typing: db.typing(start, TYPING_MINUTE_CHARS)?,
        ranked,
    };
    DATA.set(data);
    Ok(panel(db))
}

/// Linhas do painel com os dados já lidos (ex.: depois de mudar a tecla selecionada).
pub fn panel(db: &Db) -> Vec<Group> {
    DATA.with_borrow(|d| {
        let mut groups = Vec::new();
        if let Some(key) = SELECTED.get() {
            groups.push(selected_group(db, d, key));
        }

        let t = &d.typing;
        let wpm = |chars: i64, minutes: i64| {
            if minutes > 0 {
                format::int((chars as f64 / CHARS_PER_WORD / minutes as f64).round() as i64)
            } else {
                "—".to_string()
            }
        };
        groups.push(Group {
            title: "Resumo".into(),
            rows: vec![
                row("Teclas", format::int(d.total)),
                row("Caracteres", format::int(t.chars)),
                row("WPM médio (a escrever)", wpm(t.typing_chars, t.typing_minutes)),
                row("WPM de pico (1 min)", wpm(t.peak_chars, (t.peak_chars > 0) as i64)),
                row("Backspace por caráter", format::percent(t.backspaces, t.chars)),
            ],
        });

        let top_keys = d
            .ranked
            .iter()
            .take(TOP_N)
            .map(|&(k, n)| row(&label(k), format!("{} · {}", format::int(n), format::percent(n, d.total))))
            .collect();
        groups.push(Group { title: "Teclas mais usadas".into(), rows: or_none(top_keys) });

        let shortcuts = d.shortcuts.iter().map(|(c, n)| row(c, format::int(*n))).collect();
        groups.push(Group { title: "Atalhos mais usados".into(), rows: or_none(shortcuts) });
        groups
    })
}

fn or_none(rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    if rows.is_empty() { vec![row("Nenhum neste período", String::new())] } else { rows }
}

fn selected_group(db: &Db, d: &Data, key: u16) -> Group {
    let count = d.counts.get(&key).copied().unwrap_or(0);
    let rank = d.ranked.iter().position(|(k, _)| *k == key);
    let peak = d.start.and_then(|s| db.key_peak_hour(key, s).ok().flatten());
    Group {
        title: format!("Tecla selecionada: {}", label(key)),
        rows: vec![
            row("Contagem", format::int(count)),
            row("Do total", format::percent(count, d.total)),
            row("Posição", rank.map_or("—".into(), |r| format!("{}.ª de {}", r + 1, d.ranked.len()))),
            row(
                "Hora com mais uso",
                peak.map_or("—".into(), |(h, _)| format!("{h:02}:00–{:02}:00", (h + 1) % 24)),
            ),
        ],
    }
}

/// Atualiza a tecla debaixo do rato. Devolve `true` se for preciso redesenhar.
pub fn on_mouse_move(x: i32, y: i32) -> bool {
    let hover = key_at(x, y).map(|k| (k, x, y));
    hover != HOVER.replace(hover)
}

pub fn on_mouse_leave() -> bool {
    HOVER.replace(None).is_some()
}

/// Seleciona a tecla clicada; clicar outra vez nela ou fora do teclado limpa a seleção.
/// Devolve `true` se a seleção mudou.
pub fn on_click(x: i32, y: i32) -> bool {
    let key = key_at(x, y);
    let previous = SELECTED.get();
    SELECTED.set(if key == previous { None } else { key });
    SELECTED.get() != previous
}

fn key_at(x: i32, y: i32) -> Option<u16> {
    let g = GEOMETRY.get()?;
    layout_pt::at((x as f32 - g.x0) / g.unit, (y as f32 - g.y0) / g.unit).map(|k| k.id)
}

/// Retângulo de uma tecla no ecrã, já com o espaço entre teclas.
fn key_rect(g: Geometry, k: &Key, gap: f32) -> RECT {
    RECT {
        left: (g.x0 + k.x * g.unit + gap / 2.0).round() as i32,
        top: (g.y0 + k.y * g.unit + gap / 2.0).round() as i32,
        right: (g.x0 + (k.x + k.w) * g.unit - gap / 2.0).round() as i32,
        bottom: (g.y0 + (k.y + k.h) * g.unit - gap / 2.0).round() as i32,
    }
}

/// O L do Enter ISO e o retângulo da parte de cima (onde vai o texto).
fn iso_enter_shape(g: Geometry, k: &Key, gap: f32) -> ([POINT; 6], RECT) {
    let r = key_rect(g, k, gap);
    let notch_x = (g.x0 + (k.x + ISO_ENTER_NOTCH) * g.unit + gap / 2.0).round() as i32;
    let notch_y = (g.y0 + (k.y + 1.0) * g.unit - gap / 2.0).round() as i32;
    let p = |x, y| POINT { x, y };
    let points = [
        p(r.left, r.top),
        p(r.right, r.top),
        p(r.right, r.bottom),
        p(notch_x, r.bottom),
        p(notch_x, notch_y),
        p(r.left, notch_y),
    ];
    (points, RECT { bottom: notch_y, ..r })
}

fn create_font(height: i32, weight: i32) -> HFONT {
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

fn draw_text(hdc: HDC, text: &str, rc: &RECT, align: DRAW_TEXT_FORMAT) {
    let text = wide(text);
    let mut rc = *rc;
    let flags = align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
    unsafe { DrawTextW(hdc, text.as_ptr(), -1, &mut rc, flags) };
}

fn text_size(hdc: HDC, text: &str) -> SIZE {
    let w: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE { cx: 0, cy: 0 };
    unsafe { GetTextExtentPoint32W(hdc, w.as_ptr(), w.len() as i32, &mut size) };
    size
}

fn fill(hdc: HDC, rc: &RECT, hex: u32) {
    unsafe {
        SetDCBrushColor(hdc, heat::rgb(hex));
        FillRect(hdc, rc, GetStockObject(DC_BRUSH));
    }
}

/// Desenha o teclado, a legenda e o tooltip em `hdc` (o buffer da área do visual).
pub fn paint(hdc: HDC, rc: &RECT, ui_font: HFONT, log: bool) {
    let pad = px(16) as f32;
    let legend_h = px(52) as f32;
    let avail_w = rc.right as f32 - 2.0 * pad;
    let avail_h = rc.bottom as f32 - 2.0 * pad - legend_h;
    if avail_w <= 0.0 || avail_h <= 0.0 {
        GEOMETRY.set(None);
        return;
    }
    let unit = (avail_w / WIDTH).min(avail_h / HEIGHT);
    let g = Geometry {
        x0: (rc.right as f32 - unit * WIDTH) / 2.0,
        y0: pad + (avail_h - unit * HEIGHT) / 2.0,
        unit,
    };
    GEOMETRY.set(Some(g));

    DATA.with_borrow(|d| unsafe {
        let label_font = create_font((unit * 0.30) as i32, FW_NORMAL as i32);
        let count_font = create_font((unit * 0.22) as i32, FW_NORMAL as i32);
        SetBkMode(hdc, TRANSPARENT as i32);
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        let old_brush = SelectObject(hdc, GetStockObject(DC_BRUSH));
        let old_font = SelectObject(hdc, label_font);

        let gap = (unit * 0.06).max(2.0);
        let radius = (unit * 0.14) as i32;
        // Texto só se der para ler: abaixo disto ficam só as cores (e o tooltip).
        let show_labels = unit >= px(24) as f32;
        let two_lines = unit >= px(34) as f32;

        for key in layout_pt::KEYS {
            let count = d.counts.get(&key.id).copied().unwrap_or(0);
            let bg = if count > 0 { heat::color(heat::position(count, d.max, log)) } else { heat::ZERO };
            SetDCBrushColor(hdc, heat::rgb(bg));

            let text_rc = if key.id == ISO_ENTER {
                let (points, top) = iso_enter_shape(g, key, gap);
                Polygon(hdc, points.as_ptr(), points.len() as i32);
                top
            } else {
                let r = key_rect(g, key, gap);
                // Com NULL_PEN o preenchimento fica 1 px mais pequeno de cada lado.
                RoundRect(hdc, r.left, r.top, r.right + 1, r.bottom + 1, radius, radius);
                r
            };

            SetTextColor(hdc, heat::rgb(heat::text_on(bg)));
            if !show_labels {
                continue;
            }
            if two_lines && count > 0 {
                let mid = text_rc.top + (text_rc.bottom - text_rc.top) * 55 / 100;
                SelectObject(hdc, label_font);
                draw_text(hdc, key.label, &RECT { bottom: mid, ..text_rc }, DT_CENTER);
                SelectObject(hdc, count_font);
                let count_rc = RECT { top: mid, bottom: text_rc.bottom - px(2), ..text_rc };
                draw_text(hdc, &format::compact(count), &count_rc, DT_CENTER);
            } else {
                SelectObject(hdc, label_font);
                draw_text(hdc, key.label, &text_rc, DT_CENTER);
            }
        }

        // Contornos: a tecla debaixo do rato (fino) e a selecionada (grosso).
        SelectObject(hdc, GetStockObject(NULL_BRUSH));
        let hover = HOVER.get().map(|(k, _, _)| k);
        for (key, width, color) in [
            (hover, 1, heat::TEXT_SECONDARY),
            (SELECTED.get(), px(2), heat::TEXT_PRIMARY),
        ] {
            let Some(k) = key.and_then(layout_pt::find) else { continue };
            let pen = CreatePen(PS_SOLID, width, heat::rgb(color));
            let prev = SelectObject(hdc, pen);
            if k.id == ISO_ENTER {
                let (points, _) = iso_enter_shape(g, k, gap);
                Polygon(hdc, points.as_ptr(), points.len() as i32);
            } else {
                let r = key_rect(g, k, gap);
                RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius, radius);
            }
            SelectObject(hdc, prev);
            DeleteObject(pen);
        }

        SelectObject(hdc, ui_font);
        legend(hdc, g, d.max, log);
        tooltip(hdc, rc, d);

        SelectObject(hdc, old_font);
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
        DeleteObject(label_font as HGDIOBJ);
        DeleteObject(count_font as HGDIOBJ);
    });
}

/// Legenda por baixo do teclado: "Sem uso" e a barra da escala com 3 valores.
fn legend(hdc: HDC, g: Geometry, max: i64, log: bool) {
    let mut x = g.x0.round() as i32;
    let y = (g.y0 + g.unit * HEIGHT).round() as i32 + px(14);
    let sw = px(12);
    let text_h = text_size(hdc, "0").cy;
    unsafe { SetTextColor(hdc, heat::rgb(heat::TEXT_SECONDARY)) };

    fill(hdc, &RECT { left: x, top: y, right: x + sw, bottom: y + sw }, heat::ZERO);
    x += sw + px(6);
    let none = "Sem uso";
    let none_w = text_size(hdc, none).cx;
    draw_text(hdc, none, &RECT { left: x, top: y - px(4), right: x + none_w, bottom: y + sw + px(4) }, DT_LEFT);
    x += none_w + px(24);

    if max <= 0 {
        let msg = "Sem teclas registadas neste período";
        let w = text_size(hdc, msg).cx;
        draw_text(hdc, msg, &RECT { left: x, top: y - px(4), right: x + w, bottom: y + sw + px(4) }, DT_LEFT);
        return;
    }

    // Barra da escala, em degraus finos.
    let bar_w = px(220);
    let steps = 64;
    for i in 0..steps {
        let left = x + bar_w * i / steps;
        let right = x + bar_w * (i + 1) / steps;
        let t = i as f32 / (steps - 1) as f32;
        fill(hdc, &RECT { left, top: y, right, bottom: y + sw }, heat::color(t));
    }
    let labels_rc = RECT { left: x, top: y + sw + px(2), right: x + bar_w, bottom: y + sw + px(2) + text_h };
    draw_text(hdc, "1", &labels_rc, DT_LEFT);
    draw_text(hdc, &format::int(heat::value_at(0.5, max, log).max(1)), &labels_rc, DT_CENTER);
    draw_text(hdc, &format::int(max), &labels_rc, DT_RIGHT);

    let scale = if log { "escala logarítmica" } else { "escala linear" };
    let x = x + bar_w + px(12);
    let w = text_size(hdc, scale).cx;
    draw_text(hdc, scale, &RECT { left: x, top: y - px(4), right: x + w, bottom: y + sw + px(4) }, DT_LEFT);
}

/// Caixa junto ao rato com o nome da tecla e a contagem.
fn tooltip(hdc: HDC, rc: &RECT, d: &Data) {
    let Some((key, mx, my)) = HOVER.get() else { return };
    let count = d.counts.get(&key).copied().unwrap_or(0);
    let text = if count > 0 {
        format!("{} · {} ({})", label(key), format::int(count), format::percent(count, d.total))
    } else {
        format!("{} · sem uso", label(key))
    };
    let size = text_size(hdc, &text);
    let (w, h) = (size.cx + px(16), size.cy + px(10));
    // Abaixo e à direita do rato, sem sair da área.
    let left = (mx + px(14)).min(rc.right - w - px(2)).max(px(2));
    let top = if my + px(20) + h > rc.bottom { my - h - px(8) } else { my + px(20) };
    let r = RECT { left, top, right: left + w, bottom: top + h };
    unsafe {
        SelectObject(hdc, GetStockObject(DC_BRUSH));
        let prev_pen = SelectObject(hdc, GetStockObject(DC_PEN));
        SetDCBrushColor(hdc, heat::rgb(heat::SURFACE));
        SetDCPenColor(hdc, heat::rgb(heat::TEXT_SECONDARY));
        RoundRect(hdc, r.left, r.top, r.right, r.bottom, px(6), px(6));
        SelectObject(hdc, prev_pen);
        SetTextColor(hdc, heat::rgb(heat::TEXT_PRIMARY));
    }
    draw_text(hdc, &text, &r, DT_CENTER);
}
