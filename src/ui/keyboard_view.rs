//! Keyboard view: heatmap of the PT-PT keyboard (with legend and tooltip) and the panel rows
//! (selected key, summary, most used keys and shortcuts).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreatePen, DC_BRUSH, DT_CENTER, DeleteObject, FW_NORMAL, GetStockObject, HDC, HFONT, HGDIOBJ,
    NULL_BRUSH, NULL_PEN, PS_SOLID, Polygon, RoundRect, SelectObject, SetBkMode, SetDCBrushColor,
    SetTextColor, TRANSPARENT,
};

use super::draw::{self, LegendScale};
use super::layout_pt::{self, HEIGHT, ISO_ENTER, ISO_ENTER_NOTCH, Key, WIDTH};
use super::list::{Group, row};
use super::{format, heat, px};
use crate::db::{Db, PeriodStart, Typing};
use crate::keys;

/// A minute counts as "typing" with at least 25 characters (5 words).
const TYPING_MINUTE_CHARS: i64 = 25;
const CHARS_PER_WORD: f64 = 5.0;
const TOP_N: usize = 10;

#[derive(Default)]
struct Data {
    start: Option<PeriodStart>,
    /// From most used to least used.
    ranked: Vec<(u16, i64)>,
    counts: HashMap<u16, i64>,
    total: i64,
    max: i64,
    shortcuts: Vec<(String, i64)>,
    typing: Typing,
}

/// Where the keyboard was in the last paint, to know which key is under the mouse.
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
    /// Key under the mouse and the mouse position (for the tooltip).
    static HOVER: Cell<Option<(u16, i32, i32)>> = const { Cell::new(None) };
}

/// Short key name: the one from the keyboard drawing, otherwise Windows'.
pub fn label(key: u16) -> String {
    layout_pt::find(key).map_or_else(|| keys::key_name(key), |k| k.label.to_string())
}

/// Reads the period's data and returns the panel.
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

/// Panel rows from the data already read (e.g. after the selected key changes).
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
            title: "Summary".into(),
            rows: vec![
                row("Keys", format::int(d.total)),
                row("Characters", format::int(t.chars)),
                row("Average WPM (while typing)", wpm(t.typing_chars, t.typing_minutes)),
                row("Peak WPM (1 min)", wpm(t.peak_chars, (t.peak_chars > 0) as i64)),
                row("Backspace per character", format::percent(t.backspaces, t.chars)),
            ],
        });

        let top_keys = d
            .ranked
            .iter()
            .take(TOP_N)
            .map(|&(k, n)| row(&label(k), format!("{} · {}", format::int(n), format::percent(n, d.total))))
            .collect();
        groups.push(Group { title: "Most used keys".into(), rows: or_none(top_keys) });

        let shortcuts = d.shortcuts.iter().map(|(c, n)| row(c, format::int(*n))).collect();
        groups.push(Group { title: "Most used shortcuts".into(), rows: or_none(shortcuts) });
        groups
    })
}

fn or_none(rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    if rows.is_empty() { vec![row("None in this period", String::new())] } else { rows }
}

fn selected_group(db: &Db, d: &Data, key: u16) -> Group {
    let count = d.counts.get(&key).copied().unwrap_or(0);
    let rank = d.ranked.iter().position(|(k, _)| *k == key);
    let peak = d.start.and_then(|s| db.key_peak_hour(key, s).ok().flatten());
    Group {
        title: format!("Selected key: {}", label(key)),
        rows: vec![
            row("Count", format::int(count)),
            row("Of total", format::percent(count, d.total)),
            row("Rank", rank.map_or("—".into(), |r| format!("{} of {}", ordinal(r + 1), d.ranked.len()))),
            row(
                "Busiest hour",
                peak.map_or("—".into(), |(h, _)| format!("{h:02}:00–{:02}:00", (h + 1) % 24)),
            ),
        ],
    }
}

/// English ordinal: 1st, 2nd, 3rd, 4th, 11th, 12th, 13th, 21st…
fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// Updates the key under the mouse. Returns `true` if a repaint is needed.
pub fn on_mouse_move(x: i32, y: i32) -> bool {
    let hover = key_at(x, y).map(|k| (k, x, y));
    hover != HOVER.replace(hover)
}

pub fn on_mouse_leave() -> bool {
    HOVER.replace(None).is_some()
}

/// Selects the clicked key; clicking it again or outside the keyboard clears the selection.
/// Returns `true` if the selection changed.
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

/// Screen rectangle of a key, already including the gap between keys.
fn key_rect(g: Geometry, k: &Key, gap: f32) -> RECT {
    RECT {
        left: (g.x0 + k.x * g.unit + gap / 2.0).round() as i32,
        top: (g.y0 + k.y * g.unit + gap / 2.0).round() as i32,
        right: (g.x0 + (k.x + k.w) * g.unit - gap / 2.0).round() as i32,
        bottom: (g.y0 + (k.y + k.h) * g.unit - gap / 2.0).round() as i32,
    }
}

/// The L of the ISO Enter and the rectangle of its top part (where the text goes).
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

/// Paints the keyboard, the legend and the tooltip on `hdc` (the visual area's buffer).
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
        let label_font = draw::create_font((unit * 0.30) as i32, FW_NORMAL as i32);
        let count_font = draw::create_font((unit * 0.22) as i32, FW_NORMAL as i32);
        SetBkMode(hdc, TRANSPARENT as i32);
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        let old_brush = SelectObject(hdc, GetStockObject(DC_BRUSH));
        let old_font = SelectObject(hdc, label_font);

        let gap = (unit * 0.06).max(2.0);
        let radius = (unit * 0.14) as i32;
        // Text only if it is readable: below this only the colours remain (and the tooltip).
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
                // With NULL_PEN the fill is 1 px smaller on each side.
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
                draw::text(hdc, key.label, &RECT { bottom: mid, ..text_rc }, DT_CENTER);
                SelectObject(hdc, count_font);
                let count_rc = RECT { top: mid, bottom: text_rc.bottom - px(2), ..text_rc };
                draw::text(hdc, &format::compact(count), &count_rc, DT_CENTER);
            } else {
                SelectObject(hdc, label_font);
                draw::text(hdc, key.label, &text_rc, DT_CENTER);
            }
        }

        // Outlines: the key under the mouse (thin) and the selected one (thick).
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

/// Legend below the keyboard: "Unused" and the scale bar with 3 values.
fn legend(hdc: HDC, g: Geometry, max: i64, log: bool) {
    let x = g.x0.round() as i32;
    let y = (g.y0 + g.unit * HEIGHT).round() as i32 + px(14);
    let scale = (max > 0).then(|| LegendScale {
        left: "1".into(),
        mid: format::int(heat::value_at(0.5, max, log).max(1)),
        right: format::int(max),
        log,
    });
    draw::legend(hdc, x, y, "Unused", scale, "No keys recorded in this period");
}

/// Box next to the mouse with the key name and the count.
fn tooltip(hdc: HDC, rc: &RECT, d: &Data) {
    let Some((key, mx, my)) = HOVER.get() else { return };
    let count = d.counts.get(&key).copied().unwrap_or(0);
    let text = if count > 0 {
        format!("{} · {} ({})", label(key), format::int(count), format::percent(count, d.total))
    } else {
        format!("{} · unused", label(key))
    };
    draw::tooltip(hdc, rc, mx, my, &text);
}