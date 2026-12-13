//! Aggregation of events into counters, on a thread of its own.
//!
//! The hooks only send events; this is where it is decided what counts and which time bucket it falls in.
//! Everything accumulated goes into the `Delta`, which is written to SQLite every 60 s and on exit.

use std::collections::HashMap;
use std::mem;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::db::Db;
use crate::foreground;
use crate::keys;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// Bits of the modifiers held at the moment of the key-down.
pub mod mods {
    pub const CTRL: u8 = 1;
    pub const SHIFT: u8 = 2;
    pub const ALT: u8 = 4;
    pub const WIN: u8 = 8;
    /// Right Alt. On the PT layout it types characters (@, €, {), it does not make shortcuts.
    pub const ALTGR: u8 = 16;
}

#[derive(Debug)]
pub enum Event {
    KeyDown { key: u16, vk: u16, repeat: bool, mods: u8 },
    MouseMove { x: i32, y: i32 },
    MouseDown { button: Button, x: i32, y: i32 },
    /// Wheel delta (vertical or horizontal); 120 = one wheel "notch".
    Wheel { delta: i16 },
    /// The focused window changed to a process with this PID (0 = none).
    Foreground { pid: u32 },
}

pub enum Msg {
    Input(Event),
    /// Pause or resume: the interval until the next input does not count as active time.
    ResetIdle,
    /// Write now (the window is about to read the database) and reply on the channel.
    Flush(Sender<()>),
    /// New exclusion list (options window).
    SetExcluded(Vec<String>),
    /// Deletes the statistics (in memory and in the database) and replies with the result.
    DeleteAll(Sender<Result<(), String>>),
    Quit,
}

/// Size of each cell of the click heatmap, in physical pixels.
pub const CLICK_BIN_PX: i32 = 16;
const WHEEL_DELTA: f64 = 120.0;
/// Gaps longer than this between two inputs do not count as active time.
const IDLE_GAP_MS: i64 = 120_000;
const PRINT_EVERY: Duration = Duration::from_secs(5);
const FLUSH_EVERY: Duration = Duration::from_secs(60);

/// Time buckets of an event. `minute_ts`/`hour_ts` in Unix time (UTC);
/// `day` is the local date in YYYYMMDD format.
#[derive(Clone, Copy, Debug)]
pub struct TimeKey {
    pub unix_ms: i64,
    pub minute_ts: i64,
    pub hour_ts: i64,
    pub day: u32,
}

impl TimeKey {
    pub fn now() -> Self {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut st) };
        let day = st.wYear as u32 * 10_000 + st.wMonth as u32 * 100 + st.wDay as u32;
        Self::new(ms, day)
    }

    pub fn new(unix_ms: i64, day: u32) -> Self {
        let secs = unix_ms.div_euclid(1000);
        Self {
            unix_ms,
            minute_ts: secs - secs.rem_euclid(60),
            hour_ts: secs - secs.rem_euclid(3600),
            day,
        }
    }
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct Activity {
    pub keys: u64,
    pub chars: u64,
    pub backspaces: u64,
    pub clicks: u64,
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct MouseHour {
    pub distance_px: f64,
    pub scroll_ticks: f64,
    /// Indexed by `Button as usize`.
    pub clicks: [u64; 5],
}

#[derive(Default, Debug, Clone, PartialEq)]
pub struct AppDay {
    pub keys: u64,
    pub clicks: u64,
    pub active_ms: u64,
}

/// Counters accumulated since the last flush.
#[derive(Default)]
pub struct Delta {
    pub keys: HashMap<(i64, u16), u64>,
    pub shortcuts: HashMap<(i64, String), u64>,
    pub clicks: HashMap<(u32, Button, i32, i32), u64>,
    pub mouse: HashMap<i64, MouseHour>,
    pub activity: HashMap<i64, Activity>,
    /// day → executable → counters.
    pub apps: HashMap<u32, HashMap<String, AppDay>>,
}

impl Delta {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
            && self.shortcuts.is_empty()
            && self.clicks.is_empty()
            && self.mouse.is_empty()
            && self.activity.is_empty()
            && self.apps.is_empty()
    }
}

pub struct Aggregator {
    last_pos: Option<(i32, i32)>,
    last_input_ms: Option<i64>,
    app: String,
    /// The focused app is on the exclusion list: its keys do not count.
    excluded: bool,
    excluded_apps: Vec<String>,
    pub delta: Delta,
}

impl Aggregator {
    pub fn new(excluded_apps: Vec<String>) -> Self {
        Self {
            last_pos: None,
            last_input_ms: None,
            app: foreground::UNKNOWN_APP.to_string(),
            excluded: false,
            excluded_apps,
            delta: Delta::default(),
        }
    }

    pub fn apply(&mut self, ev: Event, t: TimeKey) {
        if let Event::Foreground { pid } = ev {
            self.switch_app(foreground::exe_name(pid), t);
            return;
        }

        self.touch(t);
        // Any input (including moving the mouse or scrolling) marks the minute as active,
        // even without keys or clicks: that is what the Activity view counts.
        self.delta.activity.entry(t.minute_ts).or_default();
        match ev {
            Event::KeyDown { key, vk, repeat, mods } => {
                if !repeat && !self.excluded {
                    self.key_down(key, vk, mods, t);
                }
            }
            Event::MouseMove { x, y } => self.move_to(x, y, t),
            Event::MouseDown { button, x, y } => {
                self.move_to(x, y, t);
                let bin = (t.day, button, x.div_euclid(CLICK_BIN_PX), y.div_euclid(CLICK_BIN_PX));
                *self.delta.clicks.entry(bin).or_default() += 1;
                self.delta.mouse.entry(t.hour_ts).or_default().clicks[button as usize] += 1;
                self.delta.activity.entry(t.minute_ts).or_default().clicks += 1;
                self.app_day(t).clicks += 1;
            }
            Event::Wheel { delta } => {
                let ticks = (delta as f64).abs() / WHEEL_DELTA;
                self.delta.mouse.entry(t.hour_ts).or_default().scroll_ticks += ticks;
            }
            Event::Foreground { .. } => unreachable!(),
        }
    }

    /// Switches the focused app. The time from the last input until the switch belongs to the previous app.
    pub fn switch_app(&mut self, exe: String, t: TimeKey) {
        self.touch(t);
        self.excluded = self.excluded_apps.contains(&exe);
        self.app = exe;
    }

    /// Replaces the exclusion list; it applies right away to the focused app.
    pub fn set_excluded(&mut self, apps: Vec<String>) {
        self.excluded = apps.contains(&self.app);
        self.excluded_apps = apps;
    }

    /// Records an input: the interval since the previous one counts as active time for the
    /// focused app, as long as it is not a long pause.
    fn touch(&mut self, t: TimeKey) {
        if let Some(last) = self.last_input_ms {
            let gap = t.unix_ms - last;
            if (1..=IDLE_GAP_MS).contains(&gap) {
                self.app_day(t).active_ms += gap as u64;
            }
        }
        self.last_input_ms = Some(t.unix_ms);
    }

    fn app_day(&mut self, t: TimeKey) -> &mut AppDay {
        let apps = self.delta.apps.entry(t.day).or_default();
        // Avoids cloning the name on every event when the entry already exists.
        if !apps.contains_key(&self.app) {
            apps.insert(self.app.clone(), AppDay::default());
        }
        apps.get_mut(&self.app).unwrap()
    }

    fn key_down(&mut self, key: u16, vk: u16, mods: u8, t: TimeKey) {
        // Software-injected events may arrive without a scan code.
        let key = if key == 0 { keys::key_from_vk(vk) } else { key };
        self.app_day(t).keys += 1;

        let d = &mut self.delta;
        *d.keys.entry((t.hour_ts, key)).or_default() += 1;

        let act = d.activity.entry(t.minute_ts).or_default();
        act.keys += 1;
        if let Some(combo) = shortcut(vk, key, mods) {
            *d.shortcuts.entry((t.hour_ts, combo)).or_default() += 1;
        } else if vk == keys::VK_BACK {
            act.backspaces += 1;
        } else if keys::is_char(vk) {
            act.chars += 1;
        }
    }

    fn move_to(&mut self, x: i32, y: i32, t: TimeKey) {
        if let Some((lx, ly)) = self.last_pos {
            let dist = ((x - lx) as f64).hypot((y - ly) as f64);
            if dist > 0.0 {
                self.delta.mouse.entry(t.hour_ts).or_default().distance_px += dist;
            }
        }
        self.last_pos = Some((x, y));
    }

    /// Readable summary of what is in the `Delta` (for `--debug`).
    pub fn summary(&self) -> String {
        let d = &self.delta;

        let mut per_key: HashMap<u16, u64> = HashMap::new();
        for (&(_, key), &n) in &d.keys {
            *per_key.entry(key).or_default() += n;
        }
        let total_keys: u64 = per_key.values().sum();
        let mut top_keys: Vec<_> = per_key.into_iter().collect();
        top_keys.sort_by(|a, b| b.1.cmp(&a.1));
        let top_keys: Vec<String> = top_keys
            .iter()
            .take(10)
            .map(|(k, n)| format!("{} {n}", keys::key_name(*k)))
            .collect();

        let mut per_combo: HashMap<&str, u64> = HashMap::new();
        for ((_, combo), &n) in &d.shortcuts {
            *per_combo.entry(combo).or_default() += n;
        }
        let mut top_combos: Vec<_> = per_combo.into_iter().collect();
        top_combos.sort_by(|a, b| b.1.cmp(&a.1));
        let top_combos: Vec<String> =
            top_combos.iter().take(5).map(|(c, n)| format!("{c} {n}")).collect();

        let (mut chars, mut backspaces) = (0, 0);
        for a in d.activity.values() {
            chars += a.chars;
            backspaces += a.backspaces;
        }

        let mut mouse = MouseHour::default();
        for m in d.mouse.values() {
            mouse.distance_px += m.distance_px;
            mouse.scroll_ticks += m.scroll_ticks;
            for (i, c) in m.clicks.iter().enumerate() {
                mouse.clicks[i] += c;
            }
        }
        let [l, r, m, x1, x2] = mouse.clicks;

        let mut apps: Vec<(&str, &AppDay)> =
            d.apps.values().flatten().map(|(exe, a)| (exe.as_str(), a)).collect();
        apps.sort_by(|a, b| b.1.active_ms.cmp(&a.1.active_ms));
        let apps: Vec<String> = apps
            .iter()
            .take(5)
            .map(|(exe, a)| format!("{exe} {:.0}s/{}t/{}c", a.active_ms as f64 / 1000.0, a.keys, a.clicks))
            .collect();

        format!(
            "[since last flush] focused app: {}{}\n\
             keys:      {total_keys} (characters {chars}, backspace {backspaces})\n\
             top:       {}\n\
             shortcuts: {}\n\
             mouse:     {:.0} px, scroll {:.1}, clicks L {l} R {r} M {m} X {}, {} cells\n\
             apps:      {}\n",
            self.app,
            if self.excluded { " (excluded)" } else { "" },
            top_keys.join(" · "),
            top_combos.join(" · "),
            mouse.distance_px,
            mouse.scroll_ticks,
            x1 + x2,
            d.clicks.len(),
            apps.join(" · "),
        )
    }
}

/// Shortcut name ("Ctrl+Shift+T") if the key was pressed with Ctrl, Alt or Win.
fn shortcut(vk: u16, key: u16, m: u8) -> Option<String> {
    if keys::is_modifier(vk) || m & mods::ALTGR != 0 || m & (mods::CTRL | mods::ALT | mods::WIN) == 0
    {
        return None;
    }
    let mut s = String::new();
    for (bit, name) in [
        (mods::CTRL, "Ctrl"),
        (mods::ALT, "Alt"),
        (mods::SHIFT, "Shift"),
        (mods::WIN, "Win"),
    ] {
        if m & bit != 0 {
            s.push_str(name);
            s.push('+');
        }
    }
    s.push_str(&keys::label(vk, key));
    Some(s)
}

/// Writes the `Delta` and clears it. On failure, the data stays in memory for next time.
fn flush(agg: &mut Aggregator, db: &mut Option<Db>, debug: bool) {
    let Some(db) = db else { return };
    if agg.delta.is_empty() {
        return;
    }
    let started = Instant::now();
    match db.write(&agg.delta) {
        Ok(()) => {
            mem::take(&mut agg.delta);
            if debug {
                println!("[flush] written in {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
            }
        }
        Err(e) => eprintln!("[flush] write error, will retry next time: {e}"),
    }
}

/// Loop of the aggregator thread. Ends on `Msg::Quit` or when the channel closes, after
/// a final flush.
pub fn run(rx: Receiver<Msg>, mut db: Option<Db>, debug: bool) {
    let excluded = db.as_ref().map(Db::excluded_apps).unwrap_or_default();
    let mut agg = Aggregator::new(excluded);
    let mut next_print = Instant::now() + PRINT_EVERY;
    let mut next_flush = Instant::now() + FLUSH_EVERY;

    loop {
        let wait = next_print.min(next_flush).saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(Msg::Input(ev)) => agg.apply(ev, TimeKey::now()),
            Ok(Msg::ResetIdle) => agg.last_input_ms = None,
            Ok(Msg::Flush(ack)) => {
                flush(&mut agg, &mut db, debug);
                let _ = ack.send(());
            }
            Ok(Msg::SetExcluded(apps)) => agg.set_excluded(apps),
            Ok(Msg::DeleteAll(ack)) => {
                mem::take(&mut agg.delta);
                let result = match db.as_mut() {
                    Some(db) => db.delete_all().map_err(|e| e.to_string()),
                    None => Err("the database is not open".into()),
                };
                let _ = ack.send(result);
            }
            Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let now = Instant::now();
        if now >= next_print {
            if debug {
                println!("{}", agg.summary());
            }
            next_print = now + PRINT_EVERY;
        }
        if now >= next_flush {
            flush(&mut agg, &mut db, debug);
            next_flush = now + FLUSH_EVERY;
        }
    }

    if debug {
        println!("--- final ---\n{}", agg.summary());
    }
    flush(&mut agg, &mut db, debug);
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u32 = 20261206;
    const T: TimeKey = TimeKey { unix_ms: 60_000, minute_ts: 60, hour_ts: 0, day: DAY };
    const KEY_C: u16 = 0x2E;
    const VK_C: u16 = 0x43;

    fn agg() -> Aggregator {
        Aggregator::new(vec!["keepass.exe".into()])
    }

    fn at(ms: i64) -> TimeKey {
        TimeKey::new(ms, DAY)
    }

    fn down(key: u16, vk: u16, repeat: bool, mods: u8) -> Event {
        Event::KeyDown { key, vk, repeat, mods }
    }

    fn total_keys(a: &Aggregator) -> u64 {
        a.delta.keys.values().sum()
    }

    fn app<'a>(a: &'a Aggregator, exe: &str) -> &'a AppDay {
        &a.delta.apps[&DAY][exe]
    }

    #[test]
    fn time_buckets() {
        let t = TimeKey::new(7_384_500, DAY);
        assert_eq!(t.minute_ts, 7_380);
        assert_eq!(t.hour_ts, 7_200);
    }

    #[test]
    fn auto_repeat_counts_once() {
        let mut a = agg();
        a.apply(down(KEY_C, VK_C, false, 0), T);
        a.apply(down(KEY_C, VK_C, true, 0), T);
        a.apply(down(KEY_C, VK_C, true, 0), T);
        assert_eq!(total_keys(&a), 1);
        a.apply(down(KEY_C, VK_C, false, 0), T);
        assert_eq!(a.delta.keys[&(0, KEY_C)], 2);
    }

    #[test]
    fn chars_and_backspaces() {
        let mut a = agg();
        a.apply(down(KEY_C, VK_C, false, 0), T);
        a.apply(down(0x39, keys::VK_SPACE, false, 0), T);
        a.apply(down(0x0E, keys::VK_BACK, false, 0), T);
        a.apply(down(0x1C, 0x0D, false, 0), T); // Enter is not a character
        let act = &a.delta.activity[&T.minute_ts];
        assert_eq!((act.keys, act.chars, act.backspaces), (4, 2, 1));
    }

    #[test]
    fn shortcuts() {
        let mut a = agg();
        a.apply(down(KEY_C, VK_C, false, mods::CTRL), T);
        a.apply(down(KEY_C, VK_C, false, mods::CTRL | mods::SHIFT), T);
        // Shift alone is typing, not a shortcut.
        a.apply(down(KEY_C, VK_C, false, mods::SHIFT), T);
        assert_eq!(a.delta.shortcuts[&(0, "Ctrl+C".to_string())], 1);
        assert_eq!(a.delta.shortcuts[&(0, "Ctrl+Shift+C".to_string())], 1);
        assert_eq!(a.delta.shortcuts.len(), 2);
        assert_eq!(a.delta.activity[&T.minute_ts].chars, 1);
    }

    #[test]
    fn altgr_is_not_a_shortcut() {
        let mut a = agg();
        // AltGr+2 = @ on the PT layout; Windows reports Ctrl+Alt+AltGr as held.
        let m = mods::CTRL | mods::ALT | mods::ALTGR;
        a.apply(down(0x03, 0x32, false, m), T);
        assert!(a.delta.shortcuts.is_empty());
        assert_eq!(a.delta.activity[&T.minute_ts].chars, 1);
    }

    #[test]
    fn modifier_alone_is_counted_but_not_a_shortcut() {
        let mut a = agg();
        a.apply(down(0x1D, 0xA2, false, mods::CTRL), T);
        assert_eq!(total_keys(&a), 1);
        assert!(a.delta.shortcuts.is_empty());
    }

    #[test]
    fn mouse_distance_and_clicks() {
        let mut a = agg();
        a.apply(Event::MouseMove { x: 0, y: 0 }, T);
        a.apply(Event::MouseMove { x: 3, y: 4 }, T);
        a.apply(Event::MouseDown { button: Button::Right, x: -1, y: 17 }, T);
        let m = &a.delta.mouse[&0];
        assert!((m.distance_px - (5.0 + 4.0_f64.hypot(13.0))).abs() < 1e-9);
        assert_eq!(m.clicks[Button::Right as usize], 1);
        // Negative coordinates (monitor to the left of the primary) round down.
        assert_eq!(a.delta.clicks[&(DAY, Button::Right, -1, 1)], 1);
        assert_eq!(a.delta.activity[&T.minute_ts].clicks, 1);
    }

    #[test]
    fn wheel_ticks() {
        let mut a = agg();
        a.apply(Event::Wheel { delta: -120 }, T);
        a.apply(Event::Wheel { delta: 60 }, T);
        assert!((a.delta.mouse[&0].scroll_ticks - 1.5).abs() < 1e-9);
    }

    #[test]
    fn excluded_app_drops_keys_but_keeps_clicks_and_time() {
        let mut a = agg();
        a.switch_app("keepass.exe".into(), at(0));
        a.apply(down(KEY_C, VK_C, false, 0), at(1_000));
        a.apply(Event::MouseDown { button: Button::Left, x: 0, y: 0 }, at(2_000));
        assert_eq!(total_keys(&a), 0);
        assert!(a.delta.activity.values().all(|act| act.keys == 0));
        let kp = app(&a, "keepass.exe");
        assert_eq!((kp.keys, kp.clicks, kp.active_ms), (0, 1, 2_000));

        a.switch_app("code.exe".into(), at(3_000));
        a.apply(down(KEY_C, VK_C, false, 0), at(4_000));
        assert_eq!(total_keys(&a), 1);
        assert_eq!(app(&a, "code.exe").keys, 1);
    }

    #[test]
    fn active_time_splits_on_switch_and_skips_idle() {
        let mut a = agg();
        a.switch_app("code.exe".into(), at(0));
        a.apply(Event::MouseMove { x: 0, y: 0 }, at(10_000));
        a.apply(Event::MouseMove { x: 1, y: 0 }, at(15_000));
        // The time until the switch belongs to code.exe; after that, to chrome.exe.
        a.switch_app("chrome.exe".into(), at(20_000));
        a.apply(Event::MouseMove { x: 2, y: 0 }, at(21_000));
        // Pause longer than IDLE_GAP_MS: does not count.
        a.apply(Event::MouseMove { x: 3, y: 0 }, at(21_000 + IDLE_GAP_MS + 1));

        assert_eq!(app(&a, "code.exe").active_ms, 20_000);
        assert_eq!(app(&a, "chrome.exe").active_ms, 1_000);
    }

    #[test]
    fn exclusion_list_applies_to_the_current_app() {
        let mut a = agg();
        a.switch_app("notes.exe".into(), at(0));
        a.apply(down(KEY_C, VK_C, false, 0), at(1_000));
        a.set_excluded(vec!["notes.exe".into()]);
        a.apply(down(KEY_C, VK_C, false, 0), at(2_000));
        assert_eq!(total_keys(&a), 1);
        a.set_excluded(Vec::new());
        a.apply(down(KEY_C, VK_C, false, 0), at(3_000));
        assert_eq!(total_keys(&a), 2);
    }

    #[test]
    fn any_input_marks_the_minute_active() {
        let mut a = agg();
        a.apply(Event::MouseMove { x: 1, y: 1 }, at(60_000));
        a.apply(Event::Wheel { delta: 120 }, at(180_000));
        assert_eq!(a.delta.activity.len(), 2);
        assert_eq!(a.delta.activity[&60], Activity::default());
        // Switching apps is not user input.
        a.switch_app("code.exe".into(), at(300_000));
        assert_eq!(a.delta.activity.len(), 2);
    }

    #[test]
    fn delta_is_empty_after_take() {
        let mut a = agg();
        assert!(a.delta.is_empty());
        a.apply(down(KEY_C, VK_C, false, 0), T);
        assert!(!a.delta.is_empty());
        mem::take(&mut a.delta);
        assert!(a.delta.is_empty());
    }
}
