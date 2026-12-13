//! Persistence in SQLite (WAL mode).
//!
//! The aggregator hands over a `Delta` and everything is written in a single transaction, with
//! UPSERTs that add to the existing values. If the write fails, the transaction is rolled back
//! and the `Delta` is kept for the next attempt.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

use crate::aggregator::Delta;

const SCHEMA_VERSION: i32 = 2;

/// Times in Unix time (UTC) truncated to the hour/minute; `day` is the local date YYYYMMDD.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS key_counts (
    hour_ts  INTEGER NOT NULL,
    scancode INTEGER NOT NULL,  -- scan code | 0x100 if extended
    count    INTEGER NOT NULL,
    PRIMARY KEY (hour_ts, scancode)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS shortcuts (
    hour_ts INTEGER NOT NULL,
    combo   TEXT    NOT NULL,   -- e.g. 'Ctrl+Shift+T'
    count   INTEGER NOT NULL,
    PRIMARY KEY (hour_ts, combo)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS click_bins (
    day    INTEGER NOT NULL,
    button INTEGER NOT NULL,    -- 0 left, 1 right, 2 middle, 3 X1, 4 X2
    bx     INTEGER NOT NULL,    -- 16 px cell on the virtual screen
    by     INTEGER NOT NULL,
    count  INTEGER NOT NULL,
    PRIMARY KEY (day, button, bx, by)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS mouse_stats (
    hour_ts      INTEGER PRIMARY KEY,
    distance_px  REAL    NOT NULL,
    scroll_ticks REAL    NOT NULL,
    left         INTEGER NOT NULL,
    right        INTEGER NOT NULL,
    middle       INTEGER NOT NULL,
    x1           INTEGER NOT NULL,
    x2           INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS activity (
    minute_ts  INTEGER PRIMARY KEY,
    keys       INTEGER NOT NULL,
    chars      INTEGER NOT NULL,
    backspaces INTEGER NOT NULL,
    clicks     INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS app_stats (
    day       INTEGER NOT NULL,
    exe       TEXT    NOT NULL,   -- executable name only, in lowercase
    keys      INTEGER NOT NULL,
    clicks    INTEGER NOT NULL,
    active_ms INTEGER NOT NULL,
    PRIMARY KEY (day, exe)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS monitors (
    id      INTEGER PRIMARY KEY,
    left    INTEGER NOT NULL,
    top     INTEGER NOT NULL,
    right   INTEGER NOT NULL,
    bottom  INTEGER NOT NULL,
    seen_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;
";

/// Version 2: the placeholder app names were translated to English. Merges the rows stored
/// under the old Portuguese names into the new ones.
const MIGRATE_V2: &str = "
INSERT INTO app_stats (day, exe, keys, clicks, active_ms)
    SELECT day, CASE exe WHEN '(nenhuma)' THEN '(none)' ELSE '(unknown)' END,
           keys, clicks, active_ms
    FROM app_stats WHERE exe IN ('(nenhuma)', '(desconhecida)')
    ON CONFLICT DO UPDATE SET
        keys      = keys      + excluded.keys,
        clicks    = clicks    + excluded.clicks,
        active_ms = active_ms + excluded.active_ms;
DELETE FROM app_stats WHERE exe IN ('(nenhuma)', '(desconhecida)');
";

/// Password managers: while they are focused, keys do not count.
pub const DEFAULT_EXCLUDED_APPS: &str = "keepass.exe,keepassxc.exe,1password.exe,bitwarden.exe";

pub struct Db {
    conn: Connection,
}

/// List of executables typed by a person: separated by commas or lines, without
/// spaces, in lowercase and without duplicates.
pub fn parse_app_list(raw: &str) -> Vec<String> {
    let mut apps: Vec<String> = Vec::new();
    for app in raw.split([',', '\n', '\r']).map(|s| s.trim().to_lowercase()) {
        if !app.is_empty() && !apps.contains(&app) {
            apps.push(app);
        }
    }
    apps
}

/// Start of a period: local midnight in Unix time and the matching day (YYYYMMDD).
/// `ts = 0, day = 0` means "all time".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeriodStart {
    pub ts: i64,
    pub day: u32,
}

/// Typing in a period, from the `activity` table.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct Typing {
    pub chars: i64,
    pub backspaces: i64,
    /// Minutes with at least `min_chars` characters ("typing" minutes).
    pub typing_minutes: i64,
    /// Characters typed in those minutes.
    pub typing_chars: i64,
    /// Most characters in a single minute.
    pub peak_chars: i64,
}

/// Mouse totals in a period, from `mouse_stats`.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct MouseTotals {
    pub distance_px: f64,
    pub scroll_ticks: f64,
    /// Indexed like `Button`: left, right, middle, X1, X2.
    pub clicks: [i64; 5],
}

/// One application in a period, from `app_stats`.
#[derive(Default, Debug, Clone, PartialEq)]
pub struct AppTotal {
    pub exe: String,
    pub keys: i64,
    pub clicks: i64,
    pub active_ms: i64,
    /// (Local) days on which it was focused.
    pub days: i64,
    pub last_day: u32,
}


impl Db {
    /// `%LOCALAPPDATA%\KeyStats\stats.db`
    pub fn default_path() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("KeyStats")
            .join("stats.db")
    }

    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::init(Connection::open(path)?)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        // journal_mode returns a row, so it cannot go in an execute.
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
        // The window and the aggregator have their own connections: if one is writing, the other
        // waits instead of failing right away.
        conn.busy_timeout(Duration::from_secs(3))?;

        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < SCHEMA_VERSION {
            conn.execute_batch(&format!(
                "BEGIN; {SCHEMA} {MIGRATE_V2} PRAGMA user_version = {SCHEMA_VERSION}; COMMIT;"
            ))?;
        }
        Ok(Self { conn })
    }

    /// Adds the `Delta` to the database, in a single transaction.
    pub fn write(&mut self, d: &Delta) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare_cached(
                "INSERT INTO key_counts (hour_ts, scancode, count) VALUES (?1, ?2, ?3)
                 ON CONFLICT DO UPDATE SET count = count + excluded.count",
            )?;
            for (&(hour, key), &n) in &d.keys {
                st.execute(params![hour, key, n as i64])?;
            }

            let mut st = tx.prepare_cached(
                "INSERT INTO shortcuts (hour_ts, combo, count) VALUES (?1, ?2, ?3)
                 ON CONFLICT DO UPDATE SET count = count + excluded.count",
            )?;
            for ((hour, combo), &n) in &d.shortcuts {
                st.execute(params![hour, combo, n as i64])?;
            }

            let mut st = tx.prepare_cached(
                "INSERT INTO click_bins (day, button, bx, by, count) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT DO UPDATE SET count = count + excluded.count",
            )?;
            for (&(day, button, bx, by), &n) in &d.clicks {
                st.execute(params![day, button as i64, bx, by, n as i64])?;
            }

            let mut st = tx.prepare_cached(
                "INSERT INTO mouse_stats
                     (hour_ts, distance_px, scroll_ticks, left, right, middle, x1, x2)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT DO UPDATE SET
                     distance_px  = distance_px  + excluded.distance_px,
                     scroll_ticks = scroll_ticks + excluded.scroll_ticks,
                     left   = left   + excluded.left,
                     right  = right  + excluded.right,
                     middle = middle + excluded.middle,
                     x1     = x1     + excluded.x1,
                     x2     = x2     + excluded.x2",
            )?;
            for (&hour, m) in &d.mouse {
                let [l, r, mid, x1, x2] = m.clicks.map(|c| c as i64);
                st.execute(params![hour, m.distance_px, m.scroll_ticks, l, r, mid, x1, x2])?;
            }

            let mut st = tx.prepare_cached(
                "INSERT INTO activity (minute_ts, keys, chars, backspaces, clicks)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT DO UPDATE SET
                     keys       = keys       + excluded.keys,
                     chars      = chars      + excluded.chars,
                     backspaces = backspaces + excluded.backspaces,
                     clicks     = clicks     + excluded.clicks",
            )?;
            for (&minute, a) in &d.activity {
                st.execute(params![
                    minute,
                    a.keys as i64,
                    a.chars as i64,
                    a.backspaces as i64,
                    a.clicks as i64
                ])?;
            }

            let mut st = tx.prepare_cached(
                "INSERT INTO app_stats (day, exe, keys, clicks, active_ms) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT DO UPDATE SET
                     keys      = keys      + excluded.keys,
                     clicks    = clicks    + excluded.clicks,
                     active_ms = active_ms + excluded.active_ms",
            )?;
            for (&day, apps) in &d.apps {
                for (exe, a) in apps {
                    st.execute(params![day, exe, a.keys as i64, a.clicks as i64, a.active_ms as i64])?;
                }
            }
        }
        tx.commit()
    }

    /// `Some(0)` is today, `Some(6)` is the last 7 days (including today), `None` is all time.
    pub fn period_start(&self, days_back: Option<u32>) -> rusqlite::Result<PeriodStart> {
        let Some(n) = days_back else {
            return Ok(PeriodStart { ts: 0, day: 0 });
        };
        // SQLite converts using the Windows time zone, including daylight saving time.
        self.conn.query_row(
            "SELECT CAST(strftime('%s', 'now', 'localtime', 'start of day', ?1, 'utc') AS INTEGER),
                    CAST(strftime('%Y%m%d', 'now', 'localtime', 'start of day', ?1) AS INTEGER)",
            [format!("-{n} days")],
            |r| Ok(PeriodStart { ts: r.get(0)?, day: r.get(1)? }),
        )
    }

    /// Total per key, from most used to least used.
    pub fn key_totals(&self, p: PeriodStart) -> rusqlite::Result<Vec<(u16, i64)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT scancode, SUM(count) AS n FROM key_counts WHERE hour_ts >= ?1
             GROUP BY scancode ORDER BY n DESC, scancode",
        )?;
        st.query_map([p.ts], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    }

    pub fn top_shortcuts(&self, p: PeriodStart, limit: usize) -> rusqlite::Result<Vec<(String, i64)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT combo, SUM(count) AS n FROM shortcuts WHERE hour_ts >= ?1
             GROUP BY combo ORDER BY n DESC, combo LIMIT ?2",
        )?;
        st.query_map(params![p.ts, limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    }

    pub fn typing(&self, p: PeriodStart, min_chars: i64) -> rusqlite::Result<Typing> {
        self.conn.query_row(
            "SELECT COALESCE(SUM(chars), 0), COALESCE(SUM(backspaces), 0),
                    COALESCE(SUM(chars >= ?2), 0),
                    COALESCE(SUM(CASE WHEN chars >= ?2 THEN chars ELSE 0 END), 0),
                    COALESCE(MAX(chars), 0)
             FROM activity WHERE minute_ts >= ?1",
            params![p.ts, min_chars],
            |r| {
                Ok(Typing {
                    chars: r.get(0)?,
                    backspaces: r.get(1)?,
                    typing_minutes: r.get(2)?,
                    typing_chars: r.get(3)?,
                    peak_chars: r.get(4)?,
                })
            },
        )
    }

    /// Hour of the day (local, 0–23) in which this key was used the most, and how many times.
    pub fn key_peak_hour(&self, key: u16, p: PeriodStart) -> rusqlite::Result<Option<(u32, i64)>> {
        self.conn
            .query_row(
                "SELECT CAST(strftime('%H', hour_ts, 'unixepoch', 'localtime') AS INTEGER) AS h,
                        SUM(count) AS n
                 FROM key_counts WHERE scancode = ?1 AND hour_ts >= ?2
                 GROUP BY h ORDER BY n DESC, h LIMIT 1",
                params![key, p.ts],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// Clicks per 16 px cell: (button, bx, by, count).
    pub fn click_bins(&self, p: PeriodStart) -> rusqlite::Result<Vec<(u8, i32, i32, i64)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT button, bx, by, SUM(count) FROM click_bins WHERE day >= ?1
             GROUP BY button, bx, by",
        )?;
        st.query_map([p.day], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect()
    }

    pub fn mouse_totals(&self, p: PeriodStart) -> rusqlite::Result<MouseTotals> {
        self.conn.query_row(
            "SELECT COALESCE(SUM(distance_px), 0.0), COALESCE(SUM(scroll_ticks), 0.0),
                    COALESCE(SUM(left), 0), COALESCE(SUM(right), 0), COALESCE(SUM(middle), 0),
                    COALESCE(SUM(x1), 0), COALESCE(SUM(x2), 0)
             FROM mouse_stats WHERE hour_ts >= ?1",
            [p.ts],
            |r| {
                Ok(MouseTotals {
                    distance_px: r.get(0)?,
                    scroll_ticks: r.get(1)?,
                    clicks: [r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?],
                })
            },
        )
    }

    /// Active minutes per (local weekday, local hour), with 0 = Monday.
    pub fn activity_grid(&self, p: PeriodStart) -> rusqlite::Result<Vec<(usize, usize, i64)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT (CAST(strftime('%w', minute_ts, 'unixepoch', 'localtime') AS INTEGER) + 6) % 7 AS wd,
                    CAST(strftime('%H', minute_ts, 'unixepoch', 'localtime') AS INTEGER) AS h,
                    COUNT(*)
             FROM activity WHERE minute_ts >= ?1 GROUP BY wd, h",
        )?;
        st.query_map([p.ts], |r| {
            Ok((r.get::<_, u32>(0)? as usize, r.get::<_, u32>(1)? as usize, r.get(2)?))
        })?
        .collect()
    }

    /// Each active minute (in order) and the local day (YYYYMMDD) it belongs to.
    pub fn activity_minutes(&self, p: PeriodStart) -> rusqlite::Result<Vec<(i64, u32)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT minute_ts, CAST(strftime('%Y%m%d', minute_ts, 'unixepoch', 'localtime') AS INTEGER)
             FROM activity WHERE minute_ts >= ?1 ORDER BY minute_ts",
        )?;
        st.query_map([p.ts], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    }

    /// Active minutes per local day ("YYYY-MM-DD") and local hour, in order (for export).
    pub fn activity_by_day_hour(&self, p: PeriodStart) -> rusqlite::Result<Vec<(String, u32, i64)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT strftime('%Y-%m-%d', minute_ts, 'unixepoch', 'localtime') AS d,
                    CAST(strftime('%H', minute_ts, 'unixepoch', 'localtime') AS INTEGER) AS h,
                    COUNT(*)
             FROM activity WHERE minute_ts >= ?1 GROUP BY d, h ORDER BY d, h",
        )?;
        st.query_map([p.ts], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect()
    }

    /// Active time (gaps ≤ 2 min between inputs) since the period's day.
    pub fn active_ms(&self, p: PeriodStart) -> rusqlite::Result<i64> {
        self.conn.query_row(
            "SELECT COALESCE(SUM(active_ms), 0) FROM app_stats WHERE day >= ?1",
            [p.day],
            |r| r.get(0),
        )
    }

    /// Totals per application (the primary key is (day, exe), so `COUNT(*)` is the number of days).
    pub fn app_totals(&self, p: PeriodStart) -> rusqlite::Result<Vec<AppTotal>> {
        let mut st = self.conn.prepare_cached(
            "SELECT exe, SUM(keys), SUM(clicks), SUM(active_ms), COUNT(*), MAX(day)
             FROM app_stats WHERE day >= ?1 GROUP BY exe",
        )?;
        st.query_map([p.day], |r| {
            Ok(AppTotal {
                exe: r.get(0)?,
                keys: r.get(1)?,
                clicks: r.get(2)?,
                active_ms: r.get(3)?,
                days: r.get(4)?,
                last_day: r.get(5)?,
            })
        })?
        .collect()
    }

    /// Day (YYYYMMDD) with the most active time in this application.
    pub fn app_best_day(&self, exe: &str, p: PeriodStart) -> rusqlite::Result<Option<(u32, i64)>> {
        self.conn
            .query_row(
                "SELECT day, active_ms FROM app_stats WHERE exe = ?1 AND day >= ?2
                 ORDER BY active_ms DESC, day DESC LIMIT 1",
                params![exe, p.day],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// Formats a Unix time in local time with SQLite's `strftime` (e.g. "%H:%M").
    pub fn local_time(&self, ts: i64, format: &str) -> rusqlite::Result<String> {
        self.conn.query_row("SELECT strftime(?2, ?1, 'unixepoch', 'localtime')", params![ts, format], |r| {
            r.get(0)
        })
    }

    pub fn setting(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// List of excluded executables (setting `excluded_apps`, comma-separated).
    pub fn excluded_apps(&self) -> Vec<String> {
        let raw = self
            .setting("excluded_apps")
            .ok()
            .flatten()
            .unwrap_or_else(|| DEFAULT_EXCLUDED_APPS.to_string());
        parse_app_list(&raw)
    }

    pub fn set_excluded_apps(&self, apps: &[String]) -> rusqlite::Result<()> {
        self.set_setting("excluded_apps", &apps.join(","))
    }

    /// Also count software-generated input (setting `count_injected`).
    pub fn count_injected(&self) -> bool {
        self.setting("count_injected").ok().flatten().as_deref() == Some("1")
    }

    pub fn set_count_injected(&self, on: bool) -> rusqlite::Result<()> {
        self.set_setting("count_injected", if on { "1" } else { "0" })
    }

    /// Check GitHub for a new version on start (setting `check_updates`, on by default).
    pub fn check_updates(&self) -> bool {
        self.setting("check_updates").ok().flatten().as_deref() != Some("0")
    }

    pub fn set_check_updates(&self, on: bool) -> rusqlite::Result<()> {
        self.set_setting("check_updates", if on { "1" } else { "0" })
    }

    /// Deletes all statistics (settings are kept) and returns the space to the disk.
    pub fn delete_all(&mut self) -> rusqlite::Result<()> {
        self.conn.execute_batch(
            "BEGIN;
             DELETE FROM key_counts; DELETE FROM shortcuts; DELETE FROM click_bins;
             DELETE FROM mouse_stats; DELETE FROM activity; DELETE FROM app_stats;
             DELETE FROM monitors;
             COMMIT;",
        )?;
        self.conn.execute_batch("VACUUM;")
    }

    #[cfg(test)]
    fn sum(&self, sql: &str) -> i64 {
        self.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aggregator::{Activity, AppDay, Button, MouseHour};

    fn sample() -> Delta {
        let mut d = Delta::default();
        d.keys.insert((3600, 0x2E), 5);
        d.keys.insert((3600, 0x39), 2);
        d.shortcuts.insert((3600, "Ctrl+C".into()), 1);
        d.clicks.insert((20261206, Button::Right, -1, 1), 3);
        d.mouse.insert(3600, MouseHour { distance_px: 10.5, scroll_ticks: 1.5, clicks: [1, 3, 0, 0, 1] });
        d.activity.insert(3660, Activity { keys: 7, chars: 6, backspaces: 1, clicks: 4 });
        d.apps.entry(20261206).or_default().insert(
            "code.exe".into(),
            AppDay { keys: 7, clicks: 4, active_ms: 1500 },
        );
        d
    }

    #[test]
    fn write_twice_sums() {
        let mut db = Db::open_in_memory().unwrap();
        let d = sample();
        db.write(&d).unwrap();
        db.write(&d).unwrap();

        assert_eq!(db.sum("SELECT count FROM key_counts WHERE scancode = 46"), 10);
        assert_eq!(db.sum("SELECT COUNT(*) FROM key_counts"), 2);
        assert_eq!(db.sum("SELECT count FROM shortcuts WHERE combo = 'Ctrl+C'"), 2);
        assert_eq!(db.sum("SELECT count FROM click_bins WHERE button = 1 AND bx = -1"), 6);
        assert_eq!(db.sum("SELECT CAST(distance_px * 10 AS INTEGER) FROM mouse_stats"), 210);
        assert_eq!(db.sum("SELECT right + x2 FROM mouse_stats"), 8);
        assert_eq!(db.sum("SELECT chars FROM activity"), 12);
        assert_eq!(db.sum("SELECT active_ms FROM app_stats WHERE exe = 'code.exe'"), 3000);
    }

    #[test]
    fn empty_delta_is_noop() {
        let mut db = Db::open_in_memory().unwrap();
        db.write(&Delta::default()).unwrap();
        assert_eq!(db.sum("SELECT COUNT(*) FROM key_counts"), 0);
    }

    #[test]
    fn excluded_apps_default_and_override() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.excluded_apps().contains(&"keepass.exe".to_string()));

        db.set_setting("excluded_apps", " Foo.EXE, ,bar.exe ").unwrap();
        assert_eq!(db.excluded_apps(), vec!["foo.exe", "bar.exe"]);

        // A saved empty list stays empty (it does not revert to the default list).
        db.set_excluded_apps(&[]).unwrap();
        assert!(db.excluded_apps().is_empty());
    }

    #[test]
    fn app_list_from_text() {
        assert_eq!(parse_app_list("KeePass.exe\r\n\r\n bitwarden.exe ,keepass.exe"), vec!["keepass.exe", "bitwarden.exe"]);
    }

    #[test]
    fn count_injected_setting() {
        let db = Db::open_in_memory().unwrap();
        assert!(!db.count_injected());
        db.set_count_injected(true).unwrap();
        assert!(db.count_injected());
    }

    #[test]
    fn check_updates_setting() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.check_updates());
        db.set_check_updates(false).unwrap();
        assert!(!db.check_updates());
        db.set_check_updates(true).unwrap();
        assert!(db.check_updates());
    }

    #[test]
    fn delete_all_keeps_settings() {
        let mut db = Db::open_in_memory().unwrap();
        db.write(&sample()).unwrap();
        db.set_count_injected(true).unwrap();
        db.delete_all().unwrap();
        for table in ["key_counts", "shortcuts", "click_bins", "mouse_stats", "activity", "app_stats"] {
            assert_eq!(db.sum(&format!("SELECT COUNT(*) FROM {table}")), 0, "{table}");
        }
        assert!(db.count_injected());
    }

    #[test]
    fn queries_respect_period_start() {
        let mut db = Db::open_in_memory().unwrap();
        db.write(&sample()).unwrap();
        let all = PeriodStart { ts: 0, day: 0 };
        assert_eq!(db.typing(all, 0).unwrap().chars, 6);
        assert_eq!(db.active_ms(all).unwrap(), 1500);

        // A period that starts after the data has nothing.
        let later = PeriodStart { ts: 7200, day: 20261207 };
        assert!(db.key_totals(later).unwrap().is_empty());
        assert_eq!(db.typing(later, 0).unwrap(), Typing::default());
        assert_eq!(db.mouse_totals(later).unwrap(), MouseTotals::default());
        assert_eq!(db.active_ms(later).unwrap(), 0);
        assert!(db.app_totals(later).unwrap().is_empty());
    }

    #[test]
    fn keyboard_queries() {
        let mut db = Db::open_in_memory().unwrap();
        let mut d = sample();
        d.keys.insert((7200, 0x2E), 4);
        d.shortcuts.insert((7200, "Alt+Tab".into()), 3);
        d.activity.insert(7260, Activity { keys: 40, chars: 35, backspaces: 2, clicks: 0 });
        db.write(&d).unwrap();
        let all = PeriodStart { ts: 0, day: 0 };

        // C: 5 + 4 = 9, Space: 2.
        assert_eq!(db.key_totals(all).unwrap(), vec![(0x2E, 9), (0x39, 2)]);
        assert_eq!(db.key_totals(PeriodStart { ts: 7200, day: 0 }).unwrap(), vec![(0x2E, 4)]);
        assert_eq!(
            db.top_shortcuts(all, 10).unwrap(),
            vec![("Alt+Tab".to_string(), 3), ("Ctrl+C".to_string(), 1)]
        );
        assert_eq!(db.top_shortcuts(all, 1).unwrap().len(), 1);

        // Only the minute with 35 characters counts as "typing" (threshold 25).
        let t = db.typing(all, 25).unwrap();
        assert_eq!((t.chars, t.backspaces), (41, 3));
        assert_eq!((t.typing_minutes, t.typing_chars, t.peak_chars), (1, 35, 35));

        // C has 5 in hour 3600 and 4 in hour 7200: the busiest hour is the first one.
        let (_, n) = db.key_peak_hour(0x2E, all).unwrap().unwrap();
        assert_eq!(n, 5);
        assert_eq!(db.key_peak_hour(0x01, all).unwrap(), None);
    }

    #[test]
    fn mouse_queries() {
        let mut db = Db::open_in_memory().unwrap();
        let mut d = sample();
        d.clicks.insert((20261206, Button::Left, 10, 5), 2);
        d.clicks.insert((20261205, Button::Left, 10, 5), 7);
        db.write(&d).unwrap();

        let all = PeriodStart { ts: 0, day: 0 };
        let mut bins = db.click_bins(all).unwrap();
        bins.sort();
        // The same button and cell on different days add up.
        assert_eq!(bins, vec![(0, 10, 5, 9), (1, -1, 1, 3)]);
        assert_eq!(db.click_bins(PeriodStart { ts: 0, day: 20261206 }).unwrap().len(), 2);

        let m = db.mouse_totals(all).unwrap();
        assert_eq!((m.distance_px, m.scroll_ticks, m.clicks), (10.5, 1.5, [1, 3, 0, 0, 1]));
    }

    #[test]
    fn activity_queries() {
        let mut db = Db::open_in_memory().unwrap();
        let mut d = Delta::default();
        for minute in [0, 60, 120, 3600, 86400 * 3] {
            d.activity.insert(1_800_000_000 + minute, Activity::default());
        }
        d.apps.entry(20270115).or_default().insert("a.exe".into(), AppDay { keys: 0, clicks: 0, active_ms: 9000 });
        db.write(&d).unwrap();
        let all = PeriodStart { ts: 0, day: 0 };

        let grid = db.activity_grid(all).unwrap();
        assert_eq!(grid.iter().map(|(_, _, n)| n).sum::<i64>(), 5);
        assert!(grid.iter().all(|&(wd, h, _)| wd < 7 && h < 24));

        let minutes = db.activity_minutes(all).unwrap();
        assert_eq!(minutes.len(), 5);
        assert!(minutes.windows(2).all(|w| w[0].0 < w[1].0));
        // The last minute is 3 days after the first.
        assert!(minutes[4].1 > minutes[0].1);

        assert_eq!(db.active_ms(all).unwrap(), 9000);
        assert_eq!(db.local_time(0, "%Y").unwrap().len(), 4);
    }

    #[test]
    fn app_queries() {
        let mut db = Db::open_in_memory().unwrap();
        let mut d = Delta::default();
        let app = |keys, clicks, active_ms| AppDay { keys, clicks, active_ms };
        d.apps.entry(20261201).or_default().insert("code.exe".into(), app(100, 10, 60_000));
        d.apps.entry(20261202).or_default().insert("code.exe".into(), app(50, 5, 120_000));
        d.apps.entry(20261202).or_default().insert("chrome.exe".into(), app(7, 30, 30_000));
        db.write(&d).unwrap();

        let mut apps = db.app_totals(PeriodStart { ts: 0, day: 0 }).unwrap();
        apps.sort_by(|a, b| a.exe.cmp(&b.exe));
        assert_eq!(apps.len(), 2);
        let code = &apps[1];
        assert_eq!((code.keys, code.clicks, code.active_ms, code.days, code.last_day), (150, 15, 180_000, 2, 20261202));

        let from_2nd = PeriodStart { ts: 0, day: 20261202 };
        assert_eq!(db.app_totals(from_2nd).unwrap().iter().find(|a| a.exe == "code.exe").unwrap().days, 1);
        assert_eq!(db.app_best_day("code.exe", PeriodStart { ts: 0, day: 0 }).unwrap(), Some((20261202, 120_000)));
        assert_eq!(db.app_best_day("nothing.exe", from_2nd).unwrap(), None);
    }

    #[test]
    fn period_start_is_local_midnight() {
        let db = Db::open_in_memory().unwrap();
        let now = crate::aggregator::TimeKey::now();
        let today = db.period_start(Some(0)).unwrap();
        assert_eq!(today.day, now.day);
        let since = now.unix_ms / 1000 - today.ts;
        assert!((0..=25 * 3600).contains(&since), "midnight was {since} s ago");

        let week = db.period_start(Some(6)).unwrap();
        assert!(week.day < today.day);
        assert!((6 * 86400 - 3600..=6 * 86400 + 3600).contains(&(today.ts - week.ts)));
        assert_eq!(db.period_start(None).unwrap(), PeriodStart { ts: 0, day: 0 });
    }

    #[test]
    fn migrate_v2_renames_placeholder_apps() {
        let mut db = Db::open_in_memory().unwrap();
        let mut d = Delta::default();
        let app = |active_ms| AppDay { keys: 1, clicks: 2, active_ms };
        d.apps.entry(20261201).or_default().insert("(nenhuma)".into(), app(1_000));
        d.apps.entry(20261201).or_default().insert("(none)".into(), app(500));
        d.apps.entry(20261202).or_default().insert("(desconhecida)".into(), app(3_000));
        d.apps.entry(20261202).or_default().insert("code.exe".into(), app(7_000));
        db.write(&d).unwrap();
        db.conn.execute_batch(MIGRATE_V2).unwrap();

        let mut apps = db.app_totals(PeriodStart { ts: 0, day: 0 }).unwrap();
        apps.sort_by(|a, b| a.exe.cmp(&b.exe));
        let got: Vec<_> = apps.iter().map(|a| (a.exe.as_str(), a.keys, a.active_ms)).collect();
        assert_eq!(got, vec![("(none)", 2, 1_500), ("(unknown)", 1, 3_000), ("code.exe", 1, 7_000)]);
    }

    #[test]
    fn opening_a_version_1_database_upgrades_it() {
        let path = std::env::temp_dir().join(format!("keystats-test-v1-{}.db", std::process::id()));
        {
            // A database as the Portuguese build left it: version 1, old placeholder names.
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA).unwrap();
            conn.execute_batch(
                "INSERT INTO app_stats VALUES (20261201, '(nenhuma)', 1, 2, 1000);
                 INSERT INTO app_stats VALUES (20261202, '(desconhecida)', 3, 4, 2000);
                 INSERT INTO app_stats VALUES (20261202, 'code.exe', 5, 6, 3000);
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.sum("PRAGMA user_version"), 2);
        let mut apps = db.app_totals(PeriodStart { ts: 0, day: 0 }).unwrap();
        apps.sort_by(|a, b| a.exe.cmp(&b.exe));
        let got: Vec<_> = apps.iter().map(|a| (a.exe.as_str(), a.active_ms)).collect();
        assert_eq!(got, vec![("(none)", 1000), ("(unknown)", 2000), ("code.exe", 3000)]);
        drop(db);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }

    #[test]
    fn reopen_keeps_data() {
        let path = std::env::temp_dir().join(format!("keystats-test-{}.db", std::process::id()));
        {
            let mut db = Db::open(&path).unwrap();
            db.write(&sample()).unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.sum("SELECT SUM(count) FROM key_counts"), 7);
        drop(db);
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
        }
    }
}
