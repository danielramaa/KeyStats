//! KeyStats: estatísticas agregadas de teclado e rato.
//!
//! Corre na bandeja: recolha + gravação em SQLite. Opções:
//! - `--debug`: imprime um resumo a cada 5 s; Ctrl+C termina (com um último flush).
//! - `--count-injected`: conta também input gerado por software (AutoHotkey, SendInput, ...).
//! - `--db <caminho>`: usa outra base de dados em vez de `%LOCALAPPDATA%\KeyStats\stats.db`.
//!   Neste modo a verificação de instância única é ignorada (útil para testes).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod aggregator;
mod autostart;
mod db;
mod foreground;
mod hooks;
mod icon;
mod keys;
mod tray;
mod ui;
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

/// Fica a true depois do último flush; o handler da consola espera por isto.
static FINISHED: AtomicBool = AtomicBool::new(false);

struct Args {
    debug: bool,
    count_injected: bool,
    db_path: PathBuf,
    custom_db: bool,
}

impl Args {
    fn parse() -> Self {
        let mut args = Args {
            debug: false,
            count_injected: false,
            db_path: Db::default_path(),
            custom_db: false,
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
                    None => eprintln!("--db precisa de um caminho"),
                },
                other => eprintln!("argumento desconhecido: {other}"),
            }
        }
        args
    }
}

/// As threads de recolha. A UI fica com isto e chama `shutdown` ao sair.
pub struct Workers {
    hooks: thread::JoinHandle<Result<(), String>>,
    aggregator: thread::JoinHandle<()>,
    quit_tx: mpsc::Sender<Msg>,
}

impl Workers {
    /// Para os hooks, faz o último flush e espera que as threads terminem.
    pub fn shutdown(self) {
        hooks::stop();
        match self.hooks.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!("erro nos hooks: {e}"),
            Err(_) => eprintln!("a thread dos hooks entrou em pânico"),
        }
        let _ = self.quit_tx.send(Msg::Quit);
        let _ = self.aggregator.join();
    }
}

fn main() {
    let args = Args::parse();
    if args.debug && !cfg!(debug_assertions) {
        // Em release o executável não tem consola; cria uma para o resumo.
        unsafe { AllocConsole() };
    }
    if !args.custom_db && win::already_running("Local\\KeyStats") {
        // Abrir o .exe outra vez abre a janela da instância que já está a correr.
        if !tray::open_in_running_instance() {
            win::message_box("O KeyStats já está a correr (ícone na bandeja).", false);
        }
        return;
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
            let text = format!("Não foi possível abrir {}: {e}", args.db_path.display());
            eprintln!("{text}");
            win::message_box(&format!("{text}\n\nOs dados ficam só em memória."), true);
            None
        }
    };

    let (tx, rx) = mpsc::channel();
    let quit_tx = tx.clone();
    let ui_context = ui::Context { db_path: args.db_path.clone(), tx: tx.clone() };

    // A opção da linha de comandos ou a definição guardada (janela de opções).
    let count_injected = args.count_injected || db.as_ref().is_some_and(Db::count_injected);
    let debug = args.debug;
    let aggregator = thread::Builder::new()
        .name("aggregator".into())
        .spawn(move || aggregator::run(rx, db, debug))
        .expect("não foi possível criar a thread agregadora");
    let hooks = thread::Builder::new()
        .name("hooks".into())
        .spawn(move || {
            let result = hooks::run(tx, count_injected);
            if let Err(e) = &result {
                win::message_box(&format!("O KeyStats não consegue recolher input: {e}"), true);
            }
            result
        })
        .expect("não foi possível criar a thread dos hooks");

    if let Err(e) = tray::run(Workers { hooks, aggregator, quit_tx }, ui_context) {
        eprintln!("erro na bandeja: {e}");
        win::message_box(&format!("Não foi possível criar o ícone na bandeja: {e}"), true);
    }
    FINISHED.store(true, Ordering::SeqCst);
}

/// Ctrl+C ou fechar a consola: pede à UI para sair; o flush é feito à saída.
unsafe extern "system" fn on_console_ctrl(ctrl_type: u32) -> BOOL {
    tray::request_quit();
    // Ao fechar a consola, o Windows mata o processo assim que o handler devolve.
    // Espera pelo flush final, no máximo ~4 s.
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
