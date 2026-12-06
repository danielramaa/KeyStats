//! Agregação dos eventos em contadores, numa thread própria.
//!
//! Os hooks só enviam eventos; aqui decide-se o que conta e em que balde de tempo cai.
//! Tudo o que se acumula fica no `Delta`, que na fase 2 passa a ser escrito no SQLite.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::keys;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// Bits de modificadores ativos no momento do key-down.
pub mod mods {
    pub const CTRL: u8 = 1;
    pub const SHIFT: u8 = 2;
    pub const ALT: u8 = 4;
    pub const WIN: u8 = 8;
    /// Alt direito. No layout PT escreve caracteres (@, €, {), não faz atalhos.
    pub const ALTGR: u8 = 16;
}

#[derive(Debug)]
pub enum Event {
    KeyDown { key: u16, vk: u16, repeat: bool, mods: u8 },
    MouseMove { x: i32, y: i32 },
    MouseDown { button: Button, x: i32, y: i32 },
    /// Delta da roda (vertical ou horizontal); 120 = um "clique" de roda.
    Wheel { delta: i16 },
}

pub enum Msg {
    Input(Event),
    Quit,
}

/// Tamanho de cada célula do heatmap de cliques, em píxeis físicos.
pub const CLICK_BIN_PX: i32 = 16;
const WHEEL_DELTA: f64 = 120.0;
const PRINT_EVERY: Duration = Duration::from_secs(5);

/// Baldes de tempo de um evento. `minute_ts`/`hour_ts` em Unix time (UTC);
/// `day` é a data local no formato AAAAMMDD.
#[derive(Clone, Copy, Debug)]
pub struct TimeKey {
    pub minute_ts: i64,
    pub hour_ts: i64,
    pub day: u32,
}

impl TimeKey {
    pub fn now() -> Self {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut st) };
        let day = st.wYear as u32 * 10_000 + st.wMonth as u32 * 100 + st.wDay as u32;
        Self::new(secs, day)
    }

    pub fn new(unix_secs: i64, day: u32) -> Self {
        Self {
            minute_ts: unix_secs - unix_secs.rem_euclid(60),
            hour_ts: unix_secs - unix_secs.rem_euclid(3600),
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
    /// Indexado por `Button as usize`.
    pub clicks: [u64; 5],
}

/// Contadores acumulados desde o último flush.
#[derive(Default)]
pub struct Delta {
    pub keys: HashMap<(i64, u16), u64>,
    pub shortcuts: HashMap<(i64, String), u64>,
    pub clicks: HashMap<(u32, Button, i32, i32), u64>,
    pub mouse: HashMap<i64, MouseHour>,
    pub activity: HashMap<i64, Activity>,
}

#[derive(Default)]
pub struct Aggregator {
    last_pos: Option<(i32, i32)>,
    pub delta: Delta,
}

impl Aggregator {
    pub fn apply(&mut self, ev: Event, t: TimeKey) {
        match ev {
            Event::KeyDown { key, vk, repeat, mods } => {
                if !repeat {
                    self.key_down(key, vk, mods, t);
                }
            }
            Event::MouseMove { x, y } => self.move_to(x, y, t),
            Event::MouseDown { button, x, y } => {
                self.move_to(x, y, t);
                let d = &mut self.delta;
                let bin = (t.day, button, x.div_euclid(CLICK_BIN_PX), y.div_euclid(CLICK_BIN_PX));
                *d.clicks.entry(bin).or_default() += 1;
                d.mouse.entry(t.hour_ts).or_default().clicks[button as usize] += 1;
                d.activity.entry(t.minute_ts).or_default().clicks += 1;
            }
            Event::Wheel { delta } => {
                let ticks = (delta as f64).abs() / WHEEL_DELTA;
                self.delta.mouse.entry(t.hour_ts).or_default().scroll_ticks += ticks;
            }
        }
    }

    fn key_down(&mut self, key: u16, vk: u16, mods: u8, t: TimeKey) {
        // Eventos injetados por software podem vir sem scan code.
        let key = if key == 0 { keys::key_from_vk(vk) } else { key };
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

    /// Resumo legível do que está no `Delta` (para `--debug`).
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

        format!(
            "teclas: {total_keys} (caracteres {chars}, backspace {backspaces})\n\
             top:     {}\n\
             atalhos: {}\n\
             rato:    {:.0} px, scroll {:.1}, cliques E {l} D {r} M {m} X {}, {} células\n",
            top_keys.join(" · "),
            top_combos.join(" · "),
            mouse.distance_px,
            mouse.scroll_ticks,
            x1 + x2,
            d.clicks.len(),
        )
    }
}

/// Nome do atalho ("Ctrl+Shift+T") se a tecla foi carregada com Ctrl, Alt ou Win.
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

/// Loop da thread agregadora. Termina com `Msg::Quit` ou quando o canal fecha.
pub fn run(rx: Receiver<Msg>, debug: bool) {
    let mut agg = Aggregator::default();
    let mut next_print = Instant::now() + PRINT_EVERY;

    loop {
        let wait = next_print.saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(Msg::Input(ev)) => agg.apply(ev, TimeKey::now()),
            Ok(Msg::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() >= next_print {
            if debug {
                println!("{}", agg.summary());
            }
            next_print = Instant::now() + PRINT_EVERY;
        }
    }

    if debug {
        println!("--- final ---\n{}", agg.summary());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: TimeKey = TimeKey { minute_ts: 60, hour_ts: 0, day: 20261206 };
    const KEY_C: u16 = 0x2E;
    const VK_C: u16 = 0x43;

    fn down(key: u16, vk: u16, repeat: bool, mods: u8) -> Event {
        Event::KeyDown { key, vk, repeat, mods }
    }

    fn total_keys(a: &Aggregator) -> u64 {
        a.delta.keys.values().sum()
    }

    #[test]
    fn time_buckets() {
        let t = TimeKey::new(7_384, 20261206);
        assert_eq!(t.minute_ts, 7_380);
        assert_eq!(t.hour_ts, 7_200);
    }

    #[test]
    fn auto_repeat_counts_once() {
        let mut a = Aggregator::default();
        a.apply(down(KEY_C, VK_C, false, 0), T);
        a.apply(down(KEY_C, VK_C, true, 0), T);
        a.apply(down(KEY_C, VK_C, true, 0), T);
        assert_eq!(total_keys(&a), 1);
        a.apply(down(KEY_C, VK_C, false, 0), T);
        assert_eq!(a.delta.keys[&(0, KEY_C)], 2);
    }

    #[test]
    fn chars_and_backspaces() {
        let mut a = Aggregator::default();
        a.apply(down(KEY_C, VK_C, false, 0), T);
        a.apply(down(0x39, keys::VK_SPACE, false, 0), T);
        a.apply(down(0x0E, keys::VK_BACK, false, 0), T);
        a.apply(down(0x1C, 0x0D, false, 0), T); // Enter não é caráter
        let act = &a.delta.activity[&T.minute_ts];
        assert_eq!((act.keys, act.chars, act.backspaces), (4, 2, 1));
    }

    #[test]
    fn shortcuts() {
        let mut a = Aggregator::default();
        a.apply(down(KEY_C, VK_C, false, mods::CTRL), T);
        a.apply(down(KEY_C, VK_C, false, mods::CTRL | mods::SHIFT), T);
        // Shift sozinho é escrever, não atalho.
        a.apply(down(KEY_C, VK_C, false, mods::SHIFT), T);
        assert_eq!(a.delta.shortcuts[&(0, "Ctrl+C".to_string())], 1);
        assert_eq!(a.delta.shortcuts[&(0, "Ctrl+Shift+C".to_string())], 1);
        assert_eq!(a.delta.shortcuts.len(), 2);
        assert_eq!(a.delta.activity[&T.minute_ts].chars, 1);
    }

    #[test]
    fn altgr_is_not_a_shortcut() {
        let mut a = Aggregator::default();
        // AltGr+2 = @ no layout PT; o Windows reporta Ctrl+Alt+AltGr em baixo.
        let m = mods::CTRL | mods::ALT | mods::ALTGR;
        a.apply(down(0x03, 0x32, false, m), T);
        assert!(a.delta.shortcuts.is_empty());
        assert_eq!(a.delta.activity[&T.minute_ts].chars, 1);
    }

    #[test]
    fn modifier_alone_is_counted_but_not_a_shortcut() {
        let mut a = Aggregator::default();
        a.apply(down(0x1D, 0xA2, false, mods::CTRL), T);
        assert_eq!(total_keys(&a), 1);
        assert!(a.delta.shortcuts.is_empty());
    }

    #[test]
    fn mouse_distance_and_clicks() {
        let mut a = Aggregator::default();
        a.apply(Event::MouseMove { x: 0, y: 0 }, T);
        a.apply(Event::MouseMove { x: 3, y: 4 }, T);
        a.apply(Event::MouseDown { button: Button::Right, x: -1, y: 17 }, T);
        let m = &a.delta.mouse[&0];
        assert!((m.distance_px - (5.0 + 4.0_f64.hypot(13.0))).abs() < 1e-9);
        assert_eq!(m.clicks[Button::Right as usize], 1);
        // Coordenadas negativas (monitor à esquerda do principal) arredondam para baixo.
        assert_eq!(a.delta.clicks[&(T.day, Button::Right, -1, 1)], 1);
        assert_eq!(a.delta.activity[&T.minute_ts].clicks, 1);
    }

    #[test]
    fn wheel_ticks() {
        let mut a = Aggregator::default();
        a.apply(Event::Wheel { delta: -120 }, T);
        a.apply(Event::Wheel { delta: 60 }, T);
        assert!((a.delta.mouse[&0].scroll_ticks - 1.5).abs() < 1e-9);
    }
}
