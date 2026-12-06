//! KeyStats: estatísticas agregadas de teclado e rato.
//!
//! Fase 1: só recolha. `--debug` imprime um resumo a cada 5 s e Ctrl+C termina.
//! `--count-injected` conta também input gerado por software (AutoHotkey, SendInput, ...).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod aggregator;
mod hooks;
mod keys;

use std::sync::mpsc;
use std::thread;

use windows_sys::Win32::System::Console::{AllocConsole, SetConsoleCtrlHandler};
use windows_sys::core::BOOL;

use aggregator::Msg;

struct Args {
    debug: bool,
    count_injected: bool,
}

impl Args {
    fn parse() -> Self {
        let mut args = Args { debug: false, count_injected: false };
        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--debug" => args.debug = true,
                "--count-injected" => args.count_injected = true,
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

    let (tx, rx) = mpsc::channel();
    let quit_tx = tx.clone();

    let debug = args.debug;
    let aggregator = thread::Builder::new()
        .name("aggregator".into())
        .spawn(move || aggregator::run(rx, debug))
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
}

/// Ctrl+C ou fechar a consola: sai do loop dos hooks e o resto termina em cascata.
unsafe extern "system" fn on_console_ctrl(_ctrl_type: u32) -> BOOL {
    hooks::stop();
    1
}
