//! KeyStats: aggregated keyboard and mouse statistics.
//!
//! Runs in the tray: collection + storage in SQLite. Options:
//! - `--debug`: prints a summary every 5 s; Ctrl+C quits (with a final flush).
//! - `--count-injected`: also counts software-generated input (AutoHotkey, SendInput, ...).
//! - `--db <path>`: uses another database instead of `%LOCALAPPDATA%\KeyStats\stats.db`.
//!   In this mode the single-instance check and the automatic update check are skipped
//!   (useful for testing).
//! - `--after-update <pid>`: used by an update to start the new version; waits for the old
//!   process to exit first.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod aggregator;
mod autostart;
mod db;
mod foreground;
mod hooks;
mod icon;
mod json;
mod keys;
mod shortcut;
mod tray;
mod ui;
mod update;
mod win;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::System::Console::{
    AllocConsole, CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
};
use windows_sys::core::BOOL;

use aggregator::Msg;
use db::Db;

/// Set to true after the final flush; the console handler waits for it.
static FINISHED: AtomicBool = AtomicBool::new(false);

struct Args {
    debug: bool,
    count_injected: bool,
    db_path: PathBuf,
    custom_db: bool,
    after_update: Option<u32>,
}

impl Args {
    fn parse() -> Self {
        let mut args = Args {
            debug: false,
            count_injected: false,
            db_path: Db::default_path(),
            custom_db: false,
            after_update: None,
        };
        let mut it = std::env::args().skip(1);
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--debug" => args.debug = true,
                "--count-injected" => args.count_injected = true,
                "--db" => match it.next() {
                    Some(path) => {
                        args.db_path = path.into();
                        args.custom_db = true;
                    }
                    None => eprintln!("--db needs a path"),
                },
                "--after-update" => args.after_update = it.next().and_then(|pid| pid.parse().ok()),
                other => eprintln!("unknown argument: {other}"),
            }
        }
        args
    }
}

/// The collection threads. The UI holds this and calls `shutdown` on exit.
pub struct Workers {
    hooks: thread::JoinHandle<Result<(), String>>,
    aggregator: thread::JoinHandle<()>,
    quit_tx: mpsc::Sender<Msg>,
}

impl Workers {
    /// Stops the hooks, does the final flush and waits for the threads to finish.
    pub fn shutdown(self) {
        hooks::stop();
        match self.hooks.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!("hooks error: {e}"),
            Err(_) => eprintln!("the hooks thread panicked"),
        }
        let _ = self.quit_tx.send(Msg::Quit);
        let _ = self.aggregator.join();
    }
}

fn main() {
    let args = Args::parse();
    if args.debug && !cfg!(debug_assertions) {
        // In release the executable has no console; create one for the summary.
        unsafe { AllocConsole() };
    }
    // After an update the previous version may still be saving its data: wait for it, so its
    // single-instance mutex is gone, and delete its old .exe.
    update::finish(args.after_update);
    if !args.custom_db && win::already_running("Local\\KeyStats") {
        // Opening the .exe again opens the window of the instance that is already running.
        if !tray::open_in_running_instance() {
            win::message_box("KeyStats is already running (icon in the tray).", false);
        }
        return;
    }
    unsafe { SetConsoleCtrlHandler(Some(on_console_ctrl), 1) };

    // Without a database collection continues, but stays in memory only.
    let db = match Db::open(&args.db_path) {
        Ok(db) => {
            if args.debug {
                println!("database: {}", args.db_path.display());
            }
            Some(db)
        }
        Err(e) => {
            let text = format!("Could not open {}: {e}", args.db_path.display());
            eprintln!("{text}");
            win::message_box(&format!("{text}\n\nData will be kept in memory only."), true);
            None
        }
    };

    let (tx, rx) = mpsc::channel();
    let quit_tx = tx.clone();
    let ui_context = ui::Context { db_path: args.db_path.clone(), tx: tx.clone() };

    // The command-line option or the saved setting (options window).
    let count_injected = args.count_injected || db.as_ref().is_some_and(Db::count_injected);
    // A "KeyStats" shortcut in the Start menu, so Windows search finds the app. Not for
    // development builds or test databases, which would point it at the wrong .exe.
    if !cfg!(debug_assertions)
        && !args.custom_db
        && let Some(db) = &db
    {
        shortcut::ensure(db);
    }
    // Development builds and test databases never replace their own .exe on their own.
    let check_updates = !cfg!(debug_assertions)
        && !args.custom_db
        && db.as_ref().is_none_or(Db::check_updates);
    let debug = args.debug;
    let aggregator = thread::Builder::new()
        .name("aggregator".into())
        .spawn(move || aggregator::run(rx, db, debug))
        .expect("could not create the aggregator thread");
    let hooks = thread::Builder::new()
        .name("hooks".into())
        .spawn(move || {
            let result = hooks::run(tx, count_injected);
            if let Err(e) = &result {
                win::message_box(&format!("KeyStats cannot collect input: {e}"), true);
            }
            result
        })
        .expect("could not create the hooks thread");

    if let Err(e) = tray::run(Workers { hooks, aggregator, quit_tx }, ui_context, check_updates) {
        eprintln!("tray error: {e}");
        win::message_box(&format!("Could not create the tray icon: {e}"), true);
    }
    FINISHED.store(true, Ordering::SeqCst);
}

/// Ctrl+C or closing the console: asks the UI to quit; the flush happens on exit.
unsafe extern "system" fn on_console_ctrl(ctrl_type: u32) -> BOOL {
    tray::request_quit();
    // When the console is closed, Windows kills the process as soon as the handler returns.
    // Wait for the final flush, at most ~4 s.
    if ctrl_type != CTRL_C_EVENT && ctrl_type != CTRL_BREAK_EVENT {
        for _ in 0..40 {
            if FINISHED.load(Ordering::SeqCst) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    1
}
