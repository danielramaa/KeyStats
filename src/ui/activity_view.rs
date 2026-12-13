//! Activity view: weekday × hour grid with the active minutes (any input) and the
//! panel rows (period summary and today).

use std::cell::{Cell, RefCell};

use windows_sys::Win32::Foundation::{RECT, SYSTEMTIME};
use windows_sys::Win32::Graphics::Gdi::{
    CreatePen, DC_BRUSH, DT_CENTER, DT_RIGHT, DeleteObject, GetStockObject, HDC, HFONT, NULL_BRUSH,
    NULL_PEN, PS_SOLID, RoundRect, SelectObject, SetBkMode, SetDCBrushColor, SetTextColor,
    TRANSPARENT,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use super::draw::{self, LegendScale};
use super::list::{Group, row};
use super::{format, heat, px};
use crate::db::{Db, PeriodStart};

const DAYS_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const DAYS_LONG: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
/// A pause longer than this (with no input at all) ends a session.
const SESSION_GAP_S: i64 = 5 * 60;

/// Session of continuous use: first and last active minute (Unix time of the start of the minute).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    pub start: i64,
    pub end: i64,
}

impl Session {
    pub fn minutes(&self) -> i64 {
        (self.end - self.start) / 60 + 1
    }
}

/// Groups (sorted) active minutes into sessions separated by pauses > 5 min.
pub fn sessions(minutes: &[i64]) -> Vec<Session> {
    let mut out: Vec<Session> = Vec::new();
    for &m in minutes {
        match out.last_mut() {
            Some(s) if m - s.end <= SESSION_GAP_S => s.end = m,
            _ => out.push(Session { start: m, end: m }),
        }
    }
    out
}

fn longest(sessions: &[Session]) -> Option<Session> {
    sessions.iter().copied().max_by_key(|s| (s.minutes(), -s.start))
}

#[derive(Default)]
struct Data {
    /// Active minutes per [weekday, Monday = 0][hour].
    grid: [[i64; 24]; 7],
    max: i64,
    active_ms: i64,
    minutes: i64,
    days: usize,
    longest: Option<(Session, String)>,
    today_first: Option<String>,
    today_last: Option<String>,
    today_minutes: i64,
    today_span_minutes: i64,
    today_sessions: usize,
    today_longest: Option<(Session, String)>,
    today_active_ms: i64,
}

#[derive(Clone, Copy)]
struct Geometry {
    x0: i32,
    y0: i32,
    cell: i32,
}

thread_local! {
    static DATA: RefCell<Data> = RefCell::new(Data::default());
    static GEOMETRY: Cell<Option<Geometry>> = const { Cell::new(None) };
    /// Cell under the mouse (day, hour) and the mouse position.
    static HOVER: Cell<Option<(usize, usize, i32, i32)>> = const { Cell::new(None) };
}

/// Reads the period's data (and today's) and returns the panel.
pub fn reload(db: &Db, start: PeriodStart) -> rusqlite::Result<Vec<Group>> {
    let mut d = Data::default();
    for (wd, h, n) in db.activity_grid(start)? {
        d.grid[wd][h] += n;
    }
    d.max = d.grid.iter().flatten().copied().max().unwrap_or(0);
    d.active_ms = db.active_ms(start)?;

    let minutes = db.activity_minutes(start)?;
    d.minutes = minutes.len() as i64;
    let mut days: Vec<u32> = minutes.iter().map(|&(_, day)| day).collect();
    days.dedup();
    d.days = days.len();
    let all: Vec<i64> = minutes.iter().map(|&(ts, _)| ts).collect();
    let when = |s: Session, format: &str| -> rusqlite::Result<(Session, String)> {
        Ok((s, db.local_time(s.start, format)?))
    };
    // Only the date (month/day): with the time the value did not fit in the panel.
    d.longest = longest(&sessions(&all)).map(|s| when(s, "%m/%d")).transpose()?;

    // Today: every period ends now, so today's minutes are already in the list.
    let today = db.period_start(Some(0))?;
    let today_minutes: Vec<i64> = minutes.iter().filter(|&&(_, day)| day == today.day).map(|&(ts, _)| ts).collect();
    d.today_minutes = today_minutes.len() as i64;
    if let (Some(&first), Some(&last)) = (today_minutes.first(), today_minutes.last()) {
        d.today_first = Some(db.local_time(first, "%H:%M")?);
        d.today_last = Some(db.local_time(last, "%H:%M")?);
        d.today_span_minutes = (last - first) / 60 + 1;
    }
    let today_sessions = sessions(&today_minutes);
    d.today_sessions = today_sessions.len();
    d.today_longest = longest(&today_sessions).map(|s| when(s, "%H:%M")).transpose()?;
    d.today_active_ms = db.active_ms(today)?;

    DATA.set(d);
    Ok(panel())
}

/// Panel rows from the data already read.
pub fn panel() -> Vec<Group> {
    DATA.with_borrow(|d| {
        let minutes = |m: i64| format::duration(m * 60_000);
        let session = |s: &Option<(Session, String)>| {
            s.as_ref().map_or("—".to_string(), |(s, when)| format!("{} ({when})", minutes(s.minutes())))
        };

        let (busiest_day, _) = busiest((0..7).map(|wd| d.grid[wd].iter().sum::<i64>()));
        let (busiest_hour, _) = busiest((0..24).map(|h| (0..7).map(|wd| d.grid[wd][h]).sum::<i64>()));
        let per_day = if d.days > 0 { d.active_ms / d.days as i64 } else { 0 };

        let period = Group {
            title: "Period summary".into(),
            rows: vec![
                row("Active time", format::duration(d.active_ms)),
                row("Minutes with activity", format::int(d.minutes)),
                row("Days with activity", format::int(d.days as i64)),
                row("Average per active day", if d.days > 0 { format::duration(per_day) } else { "—".into() }),
                row("Longest session", session(&d.longest)),
                row("Most active day", busiest_day.map_or("—".into(), |wd| DAYS_LONG[wd].to_string())),
                row("Most active hour", busiest_hour.map_or("—".into(), |h| format!("{h:02}:00–{:02}:00", (h + 1) % 24))),
            ],
        };

        let pauses = (d.today_span_minutes - d.today_minutes).max(0);
        let today = Group {
            title: "Today".into(),
            rows: vec![
                row("First activity", d.today_first.clone().unwrap_or_else(|| "—".into())),
                row("Last activity", d.today_last.clone().unwrap_or_else(|| "—".into())),
                row("Active time", format::duration(d.today_active_ms)),
                row("Sessions", format::int(d.today_sessions as i64)),
                row("Longest session", session(&d.today_longest)),
                row("Minutes without input (AFK)", if d.today_minutes > 0 { minutes(pauses) } else { "—".into() }),
            ],
        };
        vec![today, period]
    })
}

/// Index with the largest value (only if > 0).
fn busiest(values: impl Iterator<Item = i64>) -> (Option<usize>, i64) {
    values
        .enumerate()
        .fold((None, 0), |(best, max), (i, v)| if v > max { (Some(i), v) } else { (best, max) })
}

/// Updates the cell under the mouse. Returns `true` if a repaint is needed.
pub fn on_mouse_move(x: i32, y: i32) -> bool {
    let hover = GEOMETRY.get().and_then(|g| {
        let (col, row) = ((x - g.x0).div_euclid(g.cell), (y - g.y0).div_euclid(g.cell));
        ((0..24).contains(&col) && (0..7).contains(&row)).then_some((row as usize, col as usize, x, y))
    });
    hover != HOVER.replace(hover)
}

pub fn on_mouse_leave() -> bool {
    HOVER.replace(None).is_some()
}

/// Local weekday (Monday = 0) and hour right now.
fn now_cell() -> (usize, usize) {
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    ((st.wDayOfWeek as usize + 6) % 7, st.wHour as usize)
}

/// Paints the grid, the legend and the tooltip on `hdc`.
pub fn paint(hdc: HDC, rc: &RECT, ui_font: HFONT) {
    let pad = px(16);
    let label_w = px(44);
    let header_h = px(22);
    let legend_h = px(52);
    let avail_w = rc.right - 2 * pad - label_w;
    let avail_h = rc.bottom - 2 * pad - header_h - legend_h;
    let cell = (avail_w / 24).min(avail_h / 7).min(px(44));
    if cell < px(8) {
        GEOMETRY.set(None);
        return;
    }
    let grid_w = cell * 24;
    let grid_h = cell * 7;
    let x0 = (rc.right - grid_w + label_w) / 2;
    let y0 = pad + header_h + (avail_h - grid_h) / 2;
    let g = Geometry { x0, y0, cell };
    GEOMETRY.set(Some(g));

    DATA.with_borrow(|d| unsafe {
        SelectObject(hdc, ui_font);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, heat::rgb(heat::TEXT_SECONDARY));

        // Hours on top (every 3) and days on the left.
        for h in (0..24).step_by(3) {
            let x = x0 + h as i32 * cell;
            let label = RECT { left: x - cell, top: y0 - header_h, right: x + cell, bottom: y0 - px(4) };
            draw::text(hdc, &format!("{h}h"), &label, DT_CENTER);
        }
        for (wd, name) in DAYS_SHORT.iter().enumerate() {
            let y = y0 + wd as i32 * cell;
            let label = RECT { left: x0 - label_w, top: y, right: x0 - px(8), bottom: y + cell };
            draw::text(hdc, name, &label, DT_RIGHT);
        }

        // Cells: 2 px gap between them and slightly rounded corners.
        let gap = px(2);
        let radius = px(4);
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        let old_brush = SelectObject(hdc, GetStockObject(DC_BRUSH));
        for (wd, hours) in d.grid.iter().enumerate() {
            for (h, &n) in hours.iter().enumerate() {
                let color = if n > 0 { heat::color(heat::position(n, d.max, false)) } else { heat::ZERO };
                SetDCBrushColor(hdc, heat::rgb(color));
                let (x, y) = (x0 + h as i32 * cell, y0 + wd as i32 * cell);
                RoundRect(hdc, x + gap / 2, y + gap / 2, x + cell - gap / 2 + 1, y + cell - gap / 2 + 1, radius, radius);
            }
        }

        // Outline on the current hour (for orientation) and on the cell under the mouse.
        SelectObject(hdc, GetStockObject(NULL_BRUSH));
        let (now_wd, now_h) = now_cell();
        let hover = HOVER.get().map(|(wd, h, _, _)| (wd, h));
        for (cell_pos, width, color) in
            [(Some((now_wd, now_h)), px(2), heat::TEXT_PRIMARY), (hover, 1, heat::TEXT_SECONDARY)]
        {
            let Some((wd, h)) = cell_pos else { continue };
            let pen = CreatePen(PS_SOLID, width, heat::rgb(color));
            let prev = SelectObject(hdc, pen);
            let (x, y) = (x0 + h as i32 * cell, y0 + wd as i32 * cell);
            RoundRect(hdc, x + gap / 2, y + gap / 2, x + cell - gap / 2, y + cell - gap / 2, radius, radius);
            SelectObject(hdc, prev);
            DeleteObject(pen);
        }
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);

        let scale = (d.max > 0).then(|| LegendScale {
            left: "1 min".into(),
            mid: format::duration(d.max * 30_000),
            right: format::duration(d.max * 60_000),
            log: false,
        });
        draw::legend(hdc, x0, y0 + grid_h + px(14), "No activity", scale, "No activity in this period");

        if let Some((wd, h, mx, my)) = HOVER.get() {
            let n = d.grid[wd][h];
            let active = if n > 0 { format!("{} active", format::duration(n * 60_000)) } else { "no activity".into() };
            let text = format!("{}, {h:02}:00–{:02}:00 · {active}", DAYS_LONG[wd], (h + 1) % 24);
            draw::tooltip(hdc, rc, mx, my, &text);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_split_on_long_pauses() {
        let m = |minute: i64| minute * 60;
        // 0–2 in a row, 4 min pause (continues), 10 min pause (new session).
        let s = sessions(&[m(0), m(1), m(2), m(6), m(16), m(17)]);
        assert_eq!(s, vec![Session { start: m(0), end: m(6) }, Session { start: m(16), end: m(17) }]);
        assert_eq!(s[0].minutes(), 7);
        assert_eq!(longest(&s), Some(s[0]));
        assert!(sessions(&[]).is_empty());
    }

    #[test]
    fn busiest_ignores_zeros() {
        assert_eq!(busiest([0, 3, 7, 7].into_iter()), (Some(2), 7));
        assert_eq!(busiest([0, 0].into_iter()), (None, 0));
    }
}
