//! Exportar a vista atual (no período escolhido) para CSV.
//!
//! Formato para o Excel em português: separador ";", vírgula decimal e UTF-8 com BOM (sem o
//! BOM o Excel lê os acentos como Latin-1).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW};

use super::{View, keyboard_view};
use crate::aggregator::CLICK_BIN_PX;
use crate::db::{Db, PeriodStart};
use crate::win::wide;

const BUTTONS: [&str; 5] = ["Esquerdo", "Direito", "Meio", "X1", "X2"];

/// Um campo CSV: entre aspas se tiver separador, aspas ou mudança de linha.
fn field(value: &str) -> String {
    if value.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// Ficheiro completo: BOM, cabeçalho e linhas separadas por CRLF.
pub fn csv(header: &[&str], rows: &[Vec<String>]) -> String {
    let mut out = String::from("\u{FEFF}");
    let line = |cells: Vec<String>| cells.iter().map(|c| field(c)).collect::<Vec<_>>().join(";") + "\r\n";
    out += &line(header.iter().map(|h| h.to_string()).collect());
    for row in rows {
        out += &line(row.clone());
    }
    out
}

/// Número com uma casa decimal e vírgula.
fn decimal(v: f64) -> String {
    format!("{v:.1}").replace('.', ",")
}

/// Cabeçalho e linhas da vista no período.
fn table(view: View, db: &Db, start: PeriodStart) -> rusqlite::Result<(Vec<&'static str>, Vec<Vec<String>>)> {
    Ok(match view {
        View::Keyboard => {
            let keys = db.key_totals(start)?;
            let total: i64 = keys.iter().map(|(_, n)| n).sum();
            let rows = keys
                .iter()
                .map(|&(key, n)| {
                    let pct = if total > 0 { n as f64 * 100.0 / total as f64 } else { 0.0 };
                    vec![keyboard_view::label(key), format!("0x{key:03X}"), n.to_string(), decimal(pct)]
                })
                .collect();
            (vec!["Tecla", "Scan code", "Contagem", "% do total"], rows)
        }
        View::Mouse => {
            let mut bins = db.click_bins(start)?;
            bins.sort();
            let rows = bins
                .iter()
                .map(|&(button, bx, by, n)| {
                    let name = BUTTONS.get(button as usize).copied().unwrap_or("?");
                    vec![name.to_string(), (bx * CLICK_BIN_PX).to_string(), (by * CLICK_BIN_PX).to_string(), n.to_string()]
                })
                .collect();
            (vec!["Botão", "X (px)", "Y (px)", "Cliques"], rows)
        }
        View::Activity => {
            let rows = db
                .activity_by_day_hour(start)?
                .into_iter()
                .map(|(day, hour, minutes)| vec![day, format!("{hour:02}:00"), minutes.to_string()])
                .collect();
            (vec!["Dia", "Hora", "Minutos ativos"], rows)
        }
        View::Apps => {
            let mut apps = db.app_totals(start)?;
            apps.sort_by(|a, b| b.active_ms.cmp(&a.active_ms).then(a.exe.cmp(&b.exe)));
            let rows = apps
                .iter()
                .map(|a| {
                    let last = a.last_day;
                    vec![
                        a.exe.clone(),
                        decimal(a.active_ms as f64 / 60_000.0),
                        a.keys.to_string(),
                        a.clicks.to_string(),
                        a.days.to_string(),
                        format!("{}-{:02}-{:02}", last / 10_000, last / 100 % 100, last % 100),
                    ]
                })
                .collect();
            (vec!["Aplicação", "Tempo ativo (min)", "Teclas", "Cliques", "Dias", "Último dia"], rows)
        }
    })
}

fn message(owner: HWND, text: &str, style: u32) {
    let (text, caption) = (wide(text), wide("KeyStats"));
    super::modal(|| unsafe { MessageBoxW(owner, text.as_ptr(), caption.as_ptr(), style) });
}

/// Pergunta onde guardar (diálogo do Windows). `None` se a pessoa cancelar.
fn ask_path(owner: HWND, suggested: &str) -> Option<PathBuf> {
    let mut file = [0u16; 1024];
    for (dst, src) in file.iter_mut().zip(suggested.encode_utf16().take(1000)) {
        *dst = src;
    }
    // Pares "descrição\0padrão\0", terminados por um \0 extra.
    let filter: Vec<u16> = "CSV (separado por ;)\0*.csv\0Todos os ficheiros\0*.*\0\0".encode_utf16().collect();
    let (title, ext) = (wide("Exportar para CSV"), wide("csv"));
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: ext.as_ptr(),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..unsafe { std::mem::zeroed() }
    };
    if super::modal(|| unsafe { GetSaveFileNameW(&mut ofn) }) == 0 {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file[..len])))
}

/// Dados já lidos, prontos a guardar.
pub struct Prepared {
    header: Vec<&'static str>,
    rows: Vec<Vec<String>>,
    suggested_name: String,
}

/// Lê os dados da vista. Fica separado de `save` porque o diálogo de guardar tem um loop de
/// mensagens próprio, e a ligação à base de dados não pode ficar emprestada enquanto ele está
/// aberto (sair da app nesse momento fechava a ligação a meio do empréstimo).
pub fn prepare(view: View, period_label: &str, db: Option<&Db>, start: Option<PeriodStart>) -> Result<Prepared, String> {
    let (Some(db), Some(start)) = (db, start) else {
        return Err("a base de dados não está disponível".into());
    };
    let (header, rows) = table(view, db, start).map_err(|e| e.to_string())?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let today = db.local_time(now, "%Y-%m-%d").unwrap_or_default();
    let period = period_label.to_lowercase().replace(' ', "-");
    let suggested_name = format!("keystats-{}-{period}-{today}.csv", view.slug());
    Ok(Prepared { header, rows, suggested_name })
}

/// Pergunta onde guardar, escreve o ficheiro e diz quantas linhas foram.
pub fn save(owner: HWND, prepared: Result<Prepared, String>) {
    let p = match prepared {
        Ok(p) => p,
        Err(e) => return message(owner, &format!("Não foi possível ler os dados: {e}"), MB_OK | MB_ICONERROR),
    };
    let Some(path) = ask_path(owner, &p.suggested_name) else { return };
    match std::fs::write(&path, csv(&p.header, &p.rows)) {
        Ok(()) => {
            let lines = match p.rows.len() {
                1 => "Exportada 1 linha".to_string(),
                n => format!("Exportadas {n} linhas"),
            };
            message(owner, &format!("{lines} para:\n{}", path.display()), MB_OK | MB_ICONINFORMATION)
        }
        Err(e) => message(owner, &format!("Não foi possível escrever o ficheiro: {e}"), MB_OK | MB_ICONERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aggregator::{Button, Delta};

    #[test]
    fn csv_format() {
        let out = csv(&["A", "B"], &[vec!["x;y".into(), "diz \"olá\"".into()], vec!["1".into(), "2,5".into()]]);
        assert_eq!(out, "\u{FEFF}A;B\r\n\"x;y\";\"diz \"\"olá\"\"\"\r\n1;2,5\r\n");
    }

    #[test]
    fn every_view_exports() {
        let mut db = Db::open_in_memory().unwrap();
        let mut d = Delta::default();
        d.keys.insert((3600, 0x12), 3);
        d.clicks.insert((20261206, Button::Right, 2, 3), 4);
        d.activity.insert(3660, Default::default());
        d.apps.entry(20261206).or_default().insert("code.exe".into(), Default::default());
        db.write(&d).unwrap();
        let all = PeriodStart { ts: 0, day: 0 };

        let (header, rows) = table(View::Keyboard, &db, all).unwrap();
        assert_eq!(header.len(), rows[0].len());
        assert_eq!(rows[0], ["E", "0x012", "3", "100,0"]);

        let (_, rows) = table(View::Mouse, &db, all).unwrap();
        assert_eq!(rows[0], ["Direito", "32", "48", "4"]);

        let (_, rows) = table(View::Activity, &db, all).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][2], "1");

        let (header, rows) = table(View::Apps, &db, all).unwrap();
        assert_eq!(header.len(), rows[0].len());
        assert_eq!(rows[0][5], "2026-12-06");
    }
}
