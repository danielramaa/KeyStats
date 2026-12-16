# KeyStats — Project plan

Windows app that runs 24/7 in the tray and collects **aggregated statistics** about keyboard and
mouse (never the typed text), with a native Win32 window to view heatmaps and charts.

## Goals

- **Lightweight:** < 8 MB of RAM in the background, ~0% CPU, a single `.exe` (1–3 MB).
- **Private:** counts only. No key sequences, window titles or text.
- **Simple:** native Win32 interface (tabs, lists, combos) + heatmaps drawn with GDI.
- **Robust:** if the PC shuts down suddenly, at most 60 s of data is lost.

## Stack

| Part | Technology |
|---|---|
| Language | Rust (stable), target `x86_64-pc-windows-msvc` |
| Windows API | `windows-sys` crate (direct FFI: hooks, processes, registry) |
| Tray | Direct Win32 (`Shell_NotifyIconW`, invisible window, context menu) |
| Interface | Direct Win32 (`windows-sys`): buttons, combo, ListView (comctl32 v6) and areas drawn with GDI. NWG was left out because it is no longer maintained, uses the old `winapi` crate, and the heatmaps are drawn by hand anyway. |
| Database | `rusqlite` crate with the `bundled` feature, WAL mode |
| Drawing | GDI (double buffering with `CreateCompatibleDC`) |

Data in `%LOCALAPPDATA%\KeyStats\stats.db`.

## Architecture

```
┌─────────────────────┐   mpsc    ┌──────────────────────┐  every 60 s   ┌──────────┐
│ Hooks thread        │ ────────▶ │ Aggregator thread    │ ────────────▶ │  SQLite  │
│ WH_KEYBOARD_LL      │   small   │ in-memory HashMaps   │ 1 transaction │  (WAL)   │
│ WH_MOUSE_LL         │   events  │ + focused app        │               └────▲─────┘
│ + GetMessage loop   │           └──────────▲───────────┘                    │ read
└─────────────────────┘                      │ "flush now"                    │
                                  ┌──────────┴───────────┐                    │
                                  │ UI thread (NWG)      │ ───────────────────┘
                                  │ tray + window        │
                                  └──────────────────────┘
```

Important rules:

1. **The hook callback does no work at all.** It reads the fields, sends an event on the channel
   and returns `CallNextHookEx`. If it takes longer than `LowLevelHooksTimeout`, Windows removes
   the hook without warning.
2. **The hooks live on their own thread**, with their own `GetMessageW`. That way, when the UI is
   drawing or running queries, the hooks are not blocked.
3. **The UI always reads from SQLite.** When the window opens or the period changes, it first
   asks the aggregator for a "flush now" so it shows up-to-date data.
4. **Mouse movements are not stored one by one.** The aggregator only sums the distance.
5. Per-monitor DPI v2 declared in the manifest (`res/app.manifest`), so the UI and the monitor
   rectangles are in real pixels. The `pt` of the mouse hooks is always in physical pixels.

## Interface

A single window, with four buttons at the top (**Keyboard**, **Mouse**, **Activity** and
**Applications**) that switch the view. Every view has the same layout: the visual
(heatmap, grid or list) on the left and the **Statistics** panel on the right.

```
┌─ KeyStats ─────────────────────────────────────────────────[_][□][X]┐
│ [■Keyboard■][ Mouse ][ Activity ][ Applications ]  Period: [Today ▼] │
│                                                                      │
│  ┌──────────────────────────────────────┐   ┌─ Statistics ─────────┐ │
│  │ [Esc][F1][F2] ...                    │   │ Total:  42,318       │ │
│  │ [\][1][2][3][4][5][6][7][8][9][0]... │   │ WPM:    61 (peak 94) │ │
│  │ [Tab][Q][W][E][R][T][Y][U][I][O]...  │   │ Backspace: 6.2%      │ │
│  │ [Caps][A][S][D][F][G][H][J][K][L]... │   │                      │ │
│  │ [⇧][<][Z][X][C][V][B][N][M]...       │   │ Key     Count    %   │ │
│  │ [Ctrl][Win][Alt][ Space ][AltGr]...  │   │ Space   12,403 14.2  │ │
│  │                    heatmap (GDI)     │   │ E        8,911 10.1  │ │
│  └──────────────────────────────────────┘   │ ...                  │ │
│                                             └──────────────────────┘ │
└──────────────────────────────────────────────────────────────────────┘
```

- **View buttons:** `BS_AUTORADIOBUTTON | BS_PUSHLIKE`, so the active button stays pressed.
- **Period:** a small combo next to the buttons (Today / 7 days / 30 days / All time).
- **Resizing:** the visual on the left stretches and the Statistics panel has a fixed width (~300 px).
- **Clicking a key on the heatmap** shows that key's details in the panel: count, % of the
  total and the hour of the day in which it is used the most. Clicking outside goes back to the summary.

**Statistics panel (Keyboard):** total keys, average and peak WPM, Backspace rate,
ListView with the 10 most used keys and ListView with the most used shortcuts.

**Statistics panel (Mouse):** clicks per button, distance in metres, scroll and a button filter
for the heatmap.

**Activity view:** on the left, a 7×24 grid (weekday × hour) with intensity. In the
panel: active time, first/last activity of the day, longest session without breaks and AFK time.

**Applications view:** on the left, a sortable ListView (`.exe`, active time, % of time,
keys, clicks). In the panel: the details of the selected app. Keys and hours are not
stored per app, only the daily totals, so there is no "most used keys in it".

## Technical decisions

- **Key identifier = scan code + "extended" bit**, not the VK. The scan code is the physical
  position, so the heatmap is correct whatever layout is active. The VK is only used to
  show names and detect shortcuts.
- **Ignore auto-repeat:** inside the hook, `GetAsyncKeyState` still returns the state *before*
  the event. If the key is already down, it is a repeat. The modifiers (Ctrl, Alt,
  Shift, Win, AltGr) are read the same way and travel with the event. Key-ups are not used,
  so nothing gets "stuck" when they are lost (Win+L, admin windows).
- **AltGr:** the fake LCtrl that AltGr generates (scan code 0x21D) is ignored. With AltGr held
  there is no shortcut: it is a character (@, €, {).
- **Injected events** (`LLKHF_INJECTED` / `LLMHF_INJECTED`, coming from AutoHotkey, remote
  desktop, etc.): ignored by default, with an option to count them.
- **Focused app:** `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` → PID → `QueryFullProcessImageNameW`
  → only the `.exe` name. Cached per PID.
- **Click heatmap:** 16×16 px grid in virtual-screen coordinates. The outlines are those of the
  monitors connected **now** (`EnumDisplayMonitors` when the view opens and on
  `WM_DISPLAYCHANGE`). The `monitors` table exists but is not used. Clicks from an old
  configuration that fall outside the current monitors are still shown and count as "Outside
  the current monitors".
- **Distance in metres:** mm/px of the primary monitor (`GetDeviceCaps(HORZSIZE / HORZRES)`,
  which comes from the EDID), with 96 DPI as a fallback. The distance is only stored in pixels,
  so with monitors of different densities the value is approximate.
- **Writing with UPSERT:**
  `INSERT ... ON CONFLICT DO UPDATE SET count = count + excluded.count`.
- **Shutting down the PC:** flush on `WM_QUERYENDSESSION`/`WM_ENDSESSION` and when quitting from the tray.
- **Single instance:** named mutex (`Local\KeyStats`).
- **Start with Windows:** value in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`,
  turned on and off from the tray menu.
- **No console:** `#![windows_subsystem = "windows"]` (except with the `--debug` flag).
- **Exclusion list:** by default `keepass.exe`, `keepassxc.exe`, `1password.exe` and
  `bitwarden.exe` (setting `excluded_apps`). While one of these apps is focused, keys
  do not count anywhere. Clicks and active time do count.
- **Active time per app:** the interval between two consecutive inputs (keys, mouse, wheel) counts
  for the focused app, as long as it is ≤ 2 min. Longer pauses are AFK. When the focused app
  changes, the time until the switch belongs to the previous app.

## Database schema

```sql
-- hour_ts = start of the hour in Unix time (UTC); the time zone is applied in the UI
CREATE TABLE key_counts   (hour_ts INTEGER, scancode INTEGER, count INTEGER,
                           PRIMARY KEY (hour_ts, scancode));
CREATE TABLE shortcuts    (hour_ts INTEGER, combo TEXT, count INTEGER,      -- "Ctrl+C"
                           PRIMARY KEY (hour_ts, combo));
CREATE TABLE click_bins   (day INTEGER, button INTEGER, bx INTEGER, by INTEGER, count INTEGER,
                           PRIMARY KEY (day, button, bx, by));
CREATE TABLE mouse_stats  (hour_ts INTEGER PRIMARY KEY, distance_px REAL, scroll_ticks REAL,
                           left INTEGER, right INTEGER, middle INTEGER, x1 INTEGER, x2 INTEGER);
CREATE TABLE activity     (minute_ts INTEGER PRIMARY KEY, keys INTEGER, chars INTEGER,
                           backspaces INTEGER, clicks INTEGER);   -- for WPM, AFK and the hour×day heatmap
                           -- (one row per minute with any input, even mouse only: can be all 0)
CREATE TABLE app_stats    (day INTEGER, exe TEXT, keys INTEGER, clicks INTEGER, active_ms INTEGER,
                           PRIMARY KEY (day, exe));
CREATE TABLE monitors     (id INTEGER PRIMARY KEY, left INTEGER, top INTEGER,
                           right INTEGER, bottom INTEGER, seen_at INTEGER);
CREATE TABLE settings     (key TEXT PRIMARY KEY, value TEXT);
```

Schema version 2 (`PRAGMA user_version`) only renames the placeholder apps in `app_stats`:
`(nenhuma)` → `(none)` and `(desconhecida)` → `(unknown)`.

Estimate: a few MB per year.

## Code structure

```
KeyStats/
  Cargo.toml
  build.rs              → embeds the manifest (Common Controls v6, DPI) and the icon
  res/                  → app.ico, app.manifest, app.rc
  src/
    main.rs             → startup, single instance, DPI, wiring the threads
    hooks.rs            → LL keyboard/mouse hooks + message loop
    foreground.rs       → focused app via WinEventHook
    aggregator.rs       → in-memory counters, periodic flush, commands
    db.rs               → schema, migrations, UPSERTs, queries for the UI
    autostart.rs        → Run key in the registry
    tray.rs             → tray icon and menu, invisible window (session end)
    icon.rs             → icon drawn in code (blue / grey when paused) and the .exe's .ico
    win.rs              → Win32 utilities (UTF-16 strings, MessageBox, single instance)
    update.rs           → updates from GitHub Releases (WinHTTP, SHA-256, swapping the .exe)
    shortcut.rs         → "KeyStats" shortcut in the Start menu (IShellLinkW through COM)
    json.rs             → minimal JSON parser for the GitHub API answer
    ui/
      mod.rs            → main window: view buttons, period, layout, DPI, refresh
      canvas.rs         → visual area (GDI with double buffering)
      list.rs           → ListView in report mode (panel and tables)
      format.rs         → English-style numbers (42,318, 6.2%, 3 h 05 min)
      options.rs        → options window
      export.rs         → export the current view to CSV
      draw.rs           → text, legend and tooltip shared by the heatmaps
      heat.rs           → colour scale
      keyboard_view.rs  → keyboard heatmap + panel rows
      layout_pt.rs      → PT-PT ISO keyboard: (scancode, legend, x, y, width, height)
      monitors.rs       → connected monitors and mm per pixel
      mouse_view.rs     → click heatmap + panel rows
      activity_view.rs  → 7×24 grid + sessions + panel rows
      apps_view.rs      → sortable applications list + panel rows
```

## Phases

Each phase ends with something that works and can be tested. The UI texts quoted in phases 0–9
are given in English: the interface was in Portuguese until phase 10.

### Phase 0 — Setup ✅
- `cargo init`, dependencies, `build.rs` that embeds the manifest through the linker
  (`/MANIFEST:EMBED /MANIFESTINPUT`), release profile
  (`lto = true`, `opt-level = "s"`, `strip = true`, `panic = "abort"`).
- The icon is left for phase 9. So far no Defender exclusion has been needed.
- Debug builds have a console; release builds do not (`windows_subsystem` only in release).
- Note: Rust is not on the PATH. Use
  `C:\Users\Daniel\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin\cargo.exe`
  or add that folder to the PATH.

### Phase 1 — Collection (`--debug` mode) ✅
- `hooks.rs`: hooks thread, `KeyDown` with scan code + extended, repeat and modifiers.
  Mouse: move, buttons (including X1/X2) and wheel. Injected filter (`--count-injected`).
- `aggregator.rs`: `Delta` with keys/hour, shortcuts/hour, clicks/day in 16 px cells,
  mouse/hour and activity/minute. Prints a summary every 5 s with `--debug`.
- 8 unit tests (repeat, shortcuts, AltGr, characters/backspace, distance, cells, wheel).
- **Verified:** injected keys counted correctly (including the repeat counted once and
  `Ctrl+F24`), injected input ignored without the flag, and real keyboard and mouse captured.
  Release: 227 KB, 1 MB private / 5.7 MB working set, ~0.5% of one core with the mouse in
  constant motion.
- To do: with the mouse moving, `TimeKey::now()` runs on every event. If the CPU use bothers,
  it can be computed once per batch.

### Phase 2 — Persistence ✅
- `db.rs`: schema (version in `PRAGMA user_version`), WAL + `synchronous = NORMAL`, UPSERTs
  in a single transaction. If the write fails, the `Delta` stays in memory for the next attempt.
- Flush every 60 s and on exit. When the console is closed, the handler waits up to ~4 s for the final flush.
- `foreground.rs` + `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` on the hooks thread. The `.exe`
  name is resolved in the aggregator, not in the callback.
- Exclusion list and active time per app (see Technical decisions).
- `--db <path>` to use another database (tests).
- 15 unit tests (11 for the aggregator, 4 for `db.rs`).
- **Verified:** release with a test database: after the 60 s flush, the injected keys, the
  shortcut and the real clicks match across `key_counts`, `mouse_stats`,
  `activity`, `click_bins` and `app_stats`. The `.exe` is now 1.37 MB (embedded SQLite) and uses
  1.1 MB of private RAM.
- To inspect the real database: `sqlite3 %LOCALAPPDATA%\KeyStats\stats.db`.

### Phase 3 — Tray ✅ (one-day test still pending)
- `tray.rs`: icon with the menu Open · Pause collection · Start with Windows · Quit.
- The invisible window is top-level (not "message-only"), to receive:
  - `WM_ENDSESSION`: stops collection and flushes before Windows ends the process;
  - `TaskbarCreated`: puts the icon back if Explorer restarts or starts after us.
- `icon.rs`: icon drawn in code, on a grid of whole pixels (sharp at 16/20/24/32 px),
  blue while collecting and grey when paused. The tooltip changes to "paused".
- Pause: the hooks stay installed, but send nothing. When pausing and resuming, the
  interval does not count as active time (`Msg::ResetIdle`).
- `autostart.rs`: `KeyStats` value in `HKCU\...\Run` with the path of the current `.exe`.
- Single instance: `Local\KeyStats` mutex (ignored with `--db`). A second instance
  shows a warning and exits.
- Ctrl+C in the debug console goes through the same exit path as "Quit".
- 19 tests (+ single instance, icon and registry; the last two with `--ignored`).
- **Verified:** `WM_ENDSESSION` flushes in 10 ms and the quit request ends with
  exit code 0. In both cases the keys reach the database without waiting for the 60 s.
  Release: 1.38 MB, 1.7 MB of private RAM (11 MB working set, almost all shared system
  DLLs because of the window and the icon).
- To test by hand: the menu (pause, start with Windows), the icon in the real tray and a whole
  day running, including restarting the PC.
- Note: Windows 11 puts new icons in the hidden icons menu (^). To keep it always
  visible, drag it onto the taskbar.

### Phase 4 — Base window ✅
- Main window with the four view buttons, the period combo (Today / 7 days /
  30 days / All time), the visual area (for now it says what it will show) and the Statistics panel.
- The panel already shows the period totals: keys, characters, backspace (%), clicks,
  scroll, mouse distance in px and active time. In the following phases each view shows its
  own rows.
- On opening, on changing the period and every 60 s, the window asks the aggregator for a flush
  (`Msg::Flush`, waits at most 0.5 s) and reads through its own connection (WAL).
- Periods by local midnight, computed by SQLite (`'localtime', 'start of day'`).
- Layout on resize (the visual stretches and the panel is 300 px), minimum size, system
  font and `WM_DPICHANGED` (moving to a monitor with another scale). Tab and arrows work
  (`IsDialogMessageW`).
- The X **destroys** the window (font, controls, database connection) and the app stays in the
  tray. The view and the period are kept when reopening.
- Tray: left click opens the window, right click shows the menu, and "Open" is the default
  item. Opening the `.exe` a second time opens the window of the instance already running.
- 22 tests (+ periods, summary and formatting).
- **Verified** (release, captures with `PrintWindow`): the buttons switch the view, the period
  changes the numbers, the injected keys show up right on opening (flush on request) and the view and
  period are kept when reopening. **20 openings without leaks:** GDI 21 and USER 18 unchanged from
  the 1st to the 20th cycle, private memory from 2.27 to 2.36 MB. The second instance opens the window
  and exits. `.exe` at 1.40 MB.

### Phase 5 — Keyboard view ✅ (tooltip still to be tested by hand)
- `layout_pt.rs`: 105-key PT-PT ISO keyboard, with the numeric keypad and the L-shaped Enter.
  Identified by scan code, tested (no overlaps, hit test).
- `heat.rs`: **single-hue sequential** scale (blue ramp 100→700 from the dataviz guide), with
  0 uses in a neutral grey. The text picks dark or white by contrast (WCAG).
  Logarithmic scale by default (without it, Space leaves everything else almost white) and a
  "Logarithmic scale" checkbox in the top bar, visible only in the views with a heatmap.
- `keyboard_view.rs`:
  - heatmap with the name and the compact count ("2.5k") on each key. The number only appears
    with keys ≥ 34 px and all text disappears below 24 px;
  - legend with "Unused", the scale bar (1 · middle · maximum) and the scale type;
  - tooltip on hover ("E · 2,520 (8.9%)") and an outline on the key under the mouse;
  - clicking a key selects it (thick outline); clicking again or outside clears the selection.
- Panel with groups (ListView in group view):
  - **Selected key:** count, % of total, rank ("3rd of 54"), busiest hour;
  - **Summary:** keys, characters, average WPM, peak WPM, backspace per character;
  - **Most used keys** (10) and **Most used shortcuts** (10).
- WPM: 5 characters = 1 word. The average only uses "typing" minutes (≥ 25 characters) and the
  peak is the best minute.
- Window: opens at 1240×720 (limited to 90% of the work area) and has a minimum of 880×480.
  The panel now has a plain title instead of a groupbox (the frame left remnants when
  shrinking). The window class has `CS_HREDRAW | CS_VREDRAW`.
- 30 tests (+ layout, colour scale, keyboard queries, compact format).
- **Verified** with synthetic data (Portuguese letter frequencies, 28k keys) and captures:
  the colours match the table (Space the darkest, E with 2,520 and 8.9%, 3rd), clicking
  selects and shows the details, the linear scale works, and at the minimum size there are no
  remnants or overlaps.
- To test by hand: the tooltip and the outline on hover (cannot be simulated without moving
  your cursor) and live resizing.

### Phase 6 — Mouse view ✅ (tooltip still to be tested by hand)
- `mouse_view.rs`: the monitors appear as neutral rectangles with their name ("Monitor 1
  (primary)") and the click blob is drawn on top.
  - The 16 px grid covers the monitors and all the clicks. It gets a box blur (radius 2,
    two passes ≈ Gaussian), normalised so an isolated click is worth 1.
  - Drawing: each pixel samples the grid with bilinear interpolation into a 32-bit DIB,
    applied with `AlphaBlend`. The colour is the same blue ramp, and alpha fades in from
    0.15 clicks per cell, so there are no hard edges.
  - Legend "fewer → more clicks". The smoothed density is not a count, so the
    legend has no numbers.
  - Tooltip with the real clicks in a 48×48 px area around the mouse.
- "Buttons:" filter in the top bar (All / Left / Right / Middle / Side), only
  visible in the Mouse view. It changes the blob and the per-monitor split without re-reading
  the database. The logarithmic scale also applies here.
- Panel: **Summary** (clicks, distance in metres, scroll), **Clicks per button** (with %) and
  **Per monitor** (for the current filter, plus "Outside the current monitors" if any).
- The summary of the other views also started showing the distance in metres.
- `draw.rs`: the legend, the tooltip and the text are now shared with the Keyboard view.
- Minimum window width: 1040 px (so the button filter fits).
- 37 tests (+ blur, sampling, bounds, premultiplied alpha, queries, real monitors).
- **Verified** with about 4k synthetic clicks in typical areas (taskbar,
  tabs, close button, content). The captures show the blobs in the right places,
  and the "Right" filter shows only those clicks (260, 100% on monitor 1). The distance matches
  0.233 mm/px (27" at 2560×1440).
- To test by hand: the tooltip, and a second monitor connected (there is only one here).

### Phase 7 — Activity view ✅ (tooltip still to be tested by hand)
- **Active minute = any input**, including just moving the mouse or scrolling. The aggregator
  now creates the minute's row in `activity` on any event. Data stored before
  this phase only has minutes with keys or clicks.
- `activity_view.rs`:
  - 7×24 grid: Monday to Sunday × 0h–23h, with each cell's active minutes summed over the
    period. Uses the same blue ramp on a linear scale (the values do not have the skew of the
    keys) and grey for "no activity";
  - the current hour has a thick outline, for orientation, and the cell under the mouse a thin
    one; tooltip "Tuesday, 14:00–15:00 · 3 h 05 min active";
  - legend "1 min · middle · maximum".
- **Sessions:** consecutive active minutes, where a pause of more than 5 min starts a new
  session.
- Panel:
  - **Today:** first and last activity, active time, sessions, longest session (with the time) and
    minutes without input between the first and the last activity;
  - **Period summary:** active time, minutes with activity, days with activity, average per
    active day, longest session (with the date), most active weekday and most active hour.
- Local hours and days computed by SQLite (`strftime(..., 'localtime')`).
- 41 tests (+ sessions, activity queries, active minute with mouse only).
- **Verified** with 4 synthetic weeks (about 10k minutes, with a weekday,
  Saturday and Sunday pattern): the grid shows the right pattern, and the totals match (150 h 16 min,
  28 days, average of 5 h 22 min). "Today" only shows today's row. Real minutes with only
  mouse movement showed up during the test.

### Phase 8 — Applications view ✅ (sorting still to be tested by hand)
- A second ListView takes the place of the visual area (which is hidden in this view).
  - Columns: Application, Active time, % of time, Keys and Clicks.
  - **Sorting:** clicking a header sorts by that column, and clicking again reverses it.
    Numbers start from the largest and the name from A to Z. The arrow appears in the header.
  - Ties are broken by name. The order and the selected app are kept when changing the
    period.
- Panel:
  - **selected app:** active time, % of total, keys, clicks, keys and clicks per
    minute, days used, average per day, last day and busiest day;
  - for apps on the exclusion list, keys show as "not counted" (0 does not mean
    you did not type);
  - **Summary:** apps used, total active time and the most used one.
- "(none)" is shown as "(no focused window)" (desktop, lock screen).
- `list.rs`: list without groups, selection, sort arrow and widths by weights.
  `WM_NOTIFY` (`LVN_COLUMNCLICK`, `LVN_ITEMCHANGED`) with the notifications ignored while
  the list is being filled.
- With the four views done, the generic summary (`Db::summary`) and the placeholder text of the
  visual area were removed.
- 45 tests (+ app queries, sorting, date format).
- **Verified** with 30 synthetic days of 8 apps: the list comes sorted by time with the arrow,
  and selecting with ↓ shows the right details (60.0 keys/min and 2.0 clicks/min for
  `code.exe`, the same as generated). Clicking the header cannot be simulated from another
  process, but sorting has a unit test.

### Phase 9 — Finishing touches ✅
- **Options** (`options.rs`), from the button below the panel or from the tray menu:
  - start with Windows, program-generated input, exclusion list (one app per line,
    normalised to lowercase and without duplicates) and "Delete all data…" (with
    confirmation);
  - they apply immediately: `hooks::set_count_injected`, `Msg::SetExcluded` (also to the focused app),
    and the injected-input option is now saved (`count_injected`), besides `--count-injected`;
  - deleting is done by the aggregator (`Msg::DeleteAll`), which also clears its memory, and runs
    `VACUUM`. The options are kept;
  - the main window is disabled while the options are open; Tab, Enter and Esc
    work (`IsDialogMessageW` for both windows).
- **Export CSV** (`export.rs`): the current view for the chosen period. Uses `;`, decimal comma
  and UTF-8 with a BOM (Excel with Portuguese regional settings), with the Windows save dialog and a
  suggested name.
- **Modal dialogs and quitting:** "Quit" with the save dialog or a MessageBox open stays
  pending until they close (`ui::modal`). Before, it crashed: the main window was destroyed
  with the dialog running inside its `WM_COMMAND`. The data to export is also read
  before the dialog opens, so the database connection is not borrowed during it.
- **Icon and version in the .exe:** `res/app.ico` (8 sizes from 16 to 256 px, generated from the same
  drawing by `cargo test write_app_icon -- --ignored`) and `VERSIONINFO` (the "Description"
  KeyStats is the name shown in Task Manager), compiled with `embed-resource`.
- `busy_timeout` of 3 s on the connections: the window's and the aggregator's no longer fail if
  they write at the same time.
- README with usage, privacy, options, CSV, building and limitations.
- 52 tests (+ CSV, export of the 4 views, settings, delete, apps list, icon).
- **Verified** (release, end to end):
  - options saved and applied: the injected F24s started counting without restarting;
  - CSV exported with BOM, `;` and decimal comma;
  - "Delete" set the F24s to 0 and kept the options;
  - quitting with the options open, and with the save dialog open (after it closes),
    ends with exit code 0.
  - `.exe` at 1.85 MB.

### Phase 10 — English translation ✅
- The whole project is now in English: interface, messages, code comments, test names and
  messages, README and this plan (`PLANO.md` → `PLAN.md`).
- Numbers in the interface in English style: `42,318`, `6.2%`, `1.23 km`, compact `2.5k` /
  `1.2M` (rounded before choosing the unit, so never `10.0k` or `1000k`); dates
  stay as in Portugal, day/month/year (`06/12/2026`); weekdays Monday–Sunday; ranks as `3rd of 54`.
- **CSV:** the format stays the same (`;`, decimal comma, UTF-8 with a BOM) so it keeps opening
  directly in Excel with Portuguese regional settings; only the headers, the button names and
  the suggested name are in English (`keystats-keyboard-30-days-2026-12-07.csv`).
- **Version resource:** language 0409 (English, United States) instead of 0816.
- **Data stays compatible:** the database schema and the setting names were already in
  English. The only stored Portuguese text was the name of the placeholder apps, so schema
  version 2 renames `(nenhuma)` → `(none)` and `(desconhecida)` → `(unknown)` in `app_stats`,
  merging the rows if both names exist on the same day.
- The PT-PT keyboard layout stays: it is the physical keyboard being drawn (the Space bar
  label is now "Space").
- 54 tests (+ the version 2 migration, directly and by opening a version 1 database file).

### Phase 11 — Automatic updates ✅ (end-to-end test needs a public release)
- **Where:** GitHub Releases of `danielramaa/KeyStats` (the repository has to be public, since the
  app has no token). `GET /repos/danielramaa/KeyStats/releases/latest`; 404 = nothing published.
- **When:** 15 s after starting (release builds only, not with `--db`, and only if the
  `check_updates` setting is on, which is the default) and from "Check for updates…" in the
  tray menu, which also says when there is nothing new or the check failed.
- **Asking:** "KeyStats X is available (you have Y). Update now?". The download runs on another
  thread; the tray menu item is greyed out meanwhile.
- **Checking:** the SHA-256 comes from the asset's `digest` field or from `keystats.exe.sha256`;
  without one the update is refused. The file must also start with `MZ`.
- **Swapping:** a running `.exe` cannot be overwritten but can be renamed: `keystats.exe` →
  `keystats.old.exe`, the download → `keystats.exe` (back again if that fails). The app then
  quits through the normal path (final flush; a pending dialog delays it, as with "Quit") and
  starts the new `.exe` with `--after-update <pid>`. The new one waits up to 30 s for that
  process to exit, so the single-instance mutex is free, and deletes `keystats.old.exe`.
- **No new dependencies:** HTTPS with WinHTTP (system proxy, certificates and TLS), SHA-256 with
  `BCryptHash`, and a small JSON parser (`json.rs`). The `.exe` grew from 1.85 to 2.0 MB.
- Options: "Check for updates when KeyStats starts" (setting `check_updates`), applied on the
  next start. The options window title shows the version.
- Version 0.2.0. `release.ps1` builds, tests and publishes `vX.Y.Z` with the `.exe` and its
  `.sha256`; a test checks that `Cargo.toml`, `res/app.rc` and `res/app.manifest` agree.
- 63 tests (+ JSON, versions, release parsing, SHA-256, URLs, version resources, setting).
- **Verified:** release build; a real call to the GitHub API over WinHTTP works (it answers 404
  while the repository is private). Still to test: a full update from a published release.

### Phase 12 — Start menu shortcut ✅
- Downloading the `.exe` left the app out of Windows search. On start, `shortcut.rs` writes
  `KeyStats.lnk` in the user's Start menu programs folder (`FOLDERID_Programs`), pointing at the
  running `.exe`, with its folder as the working directory.
- The path it was made for is kept in the `shortcut_for` setting: it is only written again when
  the `.exe` is somewhere new (first run or moved). A shortcut the person deleted stays deleted,
  and updates (same path) never touch it. Not in development builds or with `--db`.
- windows-sys has no COM interfaces, so `IShellLinkW` (`SetPath`, `SetWorkingDirectory`,
  `SetDescription`) and `IPersistFile::Save` are called through their vtables. COM is set up on
  a short-lived thread of its own, so the UI thread is left as it was.
- Version 0.2.2.
- 66 tests (+ the programs folder, a real shortcut checked byte by byte, the setting).
- **Verified:** a shortcut written by the test, read back by the Windows shell, has the right
  target, working directory and description.

## Ideas for later

- Bigrams to estimate finger effort and compare layouts (Colemak, Dvorak)
- Balance between the left and the right hand
- Distance travelled by the fingers
- Weekly summary in a tray notification
- Sign the executable, so updates can also be checked by signature and not only by SHA-256
- `.msi` installer (WiX or `cargo-wix`)

## Known risks

| Risk | Mitigation |
|---|---|
| The antivirus flags the `.exe` as a keylogger | Folder exclusion. Later, sign the executable. |
| No input when the focused window is an administrator one (UIPI) | Accept the gap, or start elevated via Task Scheduler |
| The hook is removed by timeout | The callback only sends to the channel. Test with the UI blocked (phase 1). |
| NWG is barely maintained | It is stable. If needed, swap it for `winsafe`, which is the same in concept. |
| Coordinates wrong at scaling ≠ 100% | Per-monitor DPI v2 from startup |
