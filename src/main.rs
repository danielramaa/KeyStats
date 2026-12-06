//! KeyStats: estatísticas agregadas de teclado e rato.
//!
//! Recolha + gravação em SQLite. Opções:
//! - `--debug`: imprime um resumo a cada 5 s; Ctrl+C termina (com um último flush).
//! - `--count-injected`: conta também input gerado por software (AutoHotkey, SendInput, ...).
//! - `--db <caminho>`: usa outra base de dados em vez de `%LOCALAPPDATA%\KeyStats\stats.db`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod aggregator;
mod db;
mod foreground;
mod hooks;
mod keys;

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

/// Fica a true depois do último flush; o handler da consola espera por isto.
static FINISHED: AtomicBool = AtomicBool::new(false);

struct Args {
    debug: bool,
    count_injected: bool,
    db_path: PathBuf,
}

impl Args {
    fn parse() -> Self {
        let mut args = Args { debug: false, count_injected: false, db_path: Db::default_path() };
        let mut it = std::env::args().skip(1);
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--debug" => args.debug = true,
                "--count-injected" => args.count_injected = true,
                "--db" => match it.next() {
                    Some(path) => args.db_path = path.into(),
                    None => eprintln!("--db precisa de um caminho"),
                },
                other => eprintln!("argumento desconhecido: {other}"),
            }
        }
        args
    }
}

fn main() {
    let args = Args::parse();
    if args.debug && !cfg!(debug_assertions) {
        // Em release o executável não tem consola; cria uma para o resumo.
        unsafe { AllocConsole() };
    }
    unsafe { SetConsoleCtrlHandler(Some(on_console_ctrl), 1) };

    // Sem base de dados a recolha continua, mas fica só em memória.
    let db = match Db::open(&args.db_path) {
        Ok(db) => {
            if args.debug {
                println!("base de dados: {}", args.db_path.display());
            }
            Some(db)
        }
        Err(e) => {
            eprintln!("não foi possível abrir {}: {e}", args.db_path.display());
            None
        }
    };

    let (tx, rx) = mpsc::channel();
    let quit_tx = tx.clone();

    let debug = args.debug;
    let aggregator = thread::Builder::new()
        .name("aggregator".into())
        .spawn(move || aggregator::run(rx, db, debug))
        .expect("não foi possível criar a thread agregadora");
    let hooks = thread::Builder::new()
        .name("hooks".into())
        .spawn(move || hooks::run(tx, args.count_injected))
        .expect("não foi possível criar a thread dos hooks");

    match hooks.join() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => eprintln!("erro nos hooks: {e}"),
        Err(_) => eprintln!("a thread dos hooks entrou em pânico"),
    }
    let _ = quit_tx.send(Msg::Quit);
    let _ = aggregator.join();
    FINISHED.store(true, Ordering::SeqCst);
}

/// Ctrl+C ou fechar a consola: sai do loop dos hooks e o resto termina em cascata.
unsafe extern "system" fn on_console_ctrl(ctrl_type: u32) -> BOOL {
    hooks::stop();
    // Ao fechar a consola (ou terminar a sessão), o Windows mata o processo assim que o
    // handler devolve. Espera pelo flush final, no máximo ~4 s.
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
