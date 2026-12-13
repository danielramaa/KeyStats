//! Applications view: sortable list of the applications focused in the period (active time, keys,
//! clicks) and the panel with the details of the selected application.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;

use windows_sys::Win32::Foundation::HWND;

use super::format;
use super::list::{self, Group, row};
use crate::db::{AppTotal, Db, PeriodStart};
use crate::foreground::NO_APP;

/// (title, right-aligned)
pub const COLUMNS: [(&str, bool); 5] =
    [("Application", false), ("Active time", true), ("% of time", true), ("Keys", true), ("Clicks", true)];
/// Relative width of each column.
pub const WEIGHTS: [f32; 5] = [0.40, 0.18, 0.14, 0.14, 0.14];

#[derive(Default)]
struct Data {
    start: Option<PeriodStart>,
    /// In the order they appear in the list.
    apps: Vec<AppTotal>,
    total_ms: i64,
    excluded: Vec<String>,
}

thread_local! {
    static DATA: RefCell<Data> = RefCell::new(Data::default());
    /// Column and direction (descending?). Default: active time, from largest to smallest.
    static SORT: Cell<(usize, bool)> = const { Cell::new((1, true)) };
    /// Selected application, by name: survives changing the period or the order.
    static SELECTED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// While the list is being filled, selection notifications are ignored.
    static FILLING: Cell<bool> = const { Cell::new(false) };
}

/// Name to show: "(none)" is when no window had the focus (desktop,
/// lock screen).
fn display_name(exe: &str) -> &str {
    if exe == NO_APP { "(no focused window)" } else { exe }
}

/// Reads the period's data, fills the list and returns the panel.
pub fn reload(db: &Db, start: PeriodStart, list: HWND) -> rusqlite::Result<Vec<Group>> {
    let mut apps = db.app_totals(start)?;
    let (column, descending) = SORT.get();
    sort(&mut apps, column, descending);
    let total_ms = apps.iter().map(|a| a.active_ms).sum();
    DATA.set(Data { start: Some(start), apps, total_ms, excluded: db.excluded_apps() });
    fill(list);
    Ok(panel(db))
}

fn sort(apps: &mut [AppTotal], column: usize, descending: bool) {
    apps.sort_by(|a, b| {
        let order = match column {
            0 => display_name(&a.exe).to_lowercase().cmp(&display_name(&b.exe).to_lowercase()),
            // "% of time" sorts like active time.
            1 | 2 => a.active_ms.cmp(&b.active_ms),
            3 => a.keys.cmp(&b.keys),
            _ => a.clicks.cmp(&b.clicks),
        };
        let order = if descending { order.reverse() } else { order };
        // Ties always in the same order, so the list does not "jump".
        if order == Ordering::Equal { a.exe.cmp(&b.exe) } else { order }
    });
}

fn fill(list: HWND) {
    FILLING.set(true);
    DATA.with_borrow(|d| {
        let rows: Vec<Vec<String>> = d
            .apps
            .iter()
            .map(|a| {
                vec![
                    display_name(&a.exe).to_string(),
                    format::duration(a.active_ms),
                    format::percent(a.active_ms, d.total_ms),
                    format::int(a.keys),
                    format::int(a.clicks),
                ]
            })
            .collect();
        list::set_rows(list, &rows);
        let (column, descending) = SORT.get();
        list::set_sort_arrow(list, COLUMNS.len(), column, descending);
        let index = SELECTED.with_borrow(|s| s.as_ref().and_then(|exe| d.apps.iter().position(|a| &a.exe == exe)));
        list::select(list, index);
    });
    FILLING.set(false);
}

/// Click on a header: the same column reverses the direction; a new one starts from largest to
/// smallest (the name starts from A to Z).
pub fn on_column_click(list: HWND, column: usize) {
    let (current, descending) = SORT.get();
    let sort_by = if column == current { (column, !descending) } else { (column, column != 0) };
    SORT.set(sort_by);
    DATA.with_borrow_mut(|d| sort(&mut d.apps, sort_by.0, sort_by.1));
    fill(list);
}

/// The list selection changed. Returns `true` if the panel needs updating.
pub fn on_selection_changed(list: HWND) -> bool {
    if FILLING.get() {
        return false;
    }
    let exe = list::selected(list).and_then(|i| DATA.with_borrow(|d| d.apps.get(i).map(|a| a.exe.clone())));
    let changed = SELECTED.with_borrow(|s| *s != exe);
    SELECTED.set(exe);
    changed
}

/// Panel rows from the data already read.
pub fn panel(db: &Db) -> Vec<Group> {
    DATA.with_borrow(|d| {
        let mut groups = Vec::new();
        let selected = SELECTED.with_borrow(|s| s.clone());
        if let Some(a) = selected.and_then(|exe| d.apps.iter().find(|a| a.exe == exe)) {
            groups.push(app_group(db, d, a));
        }

        let top = d.apps.iter().max_by_key(|a| a.active_ms);
        groups.push(Group {
            title: "Summary".into(),
            rows: vec![
                row("Applications used", format::int(d.apps.len() as i64)),
                row("Total active time", format::duration(d.total_ms)),
                row("Most used", top.map_or("—".into(), |a| display_name(&a.exe).to_string())),
            ],
        });
        if groups.len() == 1 && !d.apps.is_empty() {
            groups.push(Group {
                title: "Details".into(),
                rows: vec![row("Click an application", String::new())],
            });
        }
        groups
    })
}

fn app_group(db: &Db, d: &Data, a: &AppTotal) -> Group {
    let minutes = a.active_ms as f64 / 60_000.0;
    let per_minute = |n: i64| {
        if minutes >= 1.0 { format!("{:.1}", n as f64 / minutes) } else { "—".into() }
    };
    let best = d.start.and_then(|s| db.app_best_day(&a.exe, s).ok().flatten());
    // In apps on the exclusion list keys are not counted: 0 does not mean "you did not type".
    let excluded = d.excluded.contains(&a.exe);

    Group {
        title: display_name(&a.exe).to_string(),
        rows: vec![
            row("Active time", format::duration(a.active_ms)),
            row("Of total time", format::percent(a.active_ms, d.total_ms)),
            row("Keys", if excluded { "not counted".into() } else { format::int(a.keys) }),
            row("Clicks", format::int(a.clicks)),
            row("Keys per minute", if excluded { "—".into() } else { per_minute(a.keys) }),
            row("Clicks per minute", per_minute(a.clicks)),
            row("Days used", format::int(a.days)),
            row("Average per day used", format::duration(a.active_ms / a.days.max(1))),
            row("Last day", format::day(a.last_day)),
            row(
                "Busiest day",
                best.map_or("—".into(), |(day, ms)| {
                    format!("{:02}/{:02} ({})", day % 100, day / 100 % 100, format::duration(ms))
                }),
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(exe: &str, keys: i64, clicks: i64, active_ms: i64) -> AppTotal {
        AppTotal { exe: exe.into(), keys, clicks, active_ms, days: 1, last_day: 20261206 }
    }

    fn names(apps: &[AppTotal]) -> Vec<&str> {
        apps.iter().map(|a| a.exe.as_str()).collect()
    }

    #[test]
    fn sorting() {
        let mut apps = vec![app("b.exe", 5, 1, 300), app("A.exe", 9, 3, 100), app("c.exe", 1, 9, 300)];
        sort(&mut apps, 1, true);
        // Tie on time: broken by name.
        assert_eq!(names(&apps), ["b.exe", "c.exe", "A.exe"]);
        sort(&mut apps, 0, false);
        assert_eq!(names(&apps), ["A.exe", "b.exe", "c.exe"]);
        sort(&mut apps, 3, true);
        assert_eq!(names(&apps), ["A.exe", "b.exe", "c.exe"]);
        sort(&mut apps, 4, true);
        assert_eq!(names(&apps), ["c.exe", "A.exe", "b.exe"]);
    }

    #[test]
    fn no_app_has_a_readable_name() {
        assert_eq!(display_name(NO_APP), "(no focused window)");
        assert_eq!(display_name("code.exe"), "code.exe");
    }
}
