//! Vista Aplicações: lista ordenável das aplicações em foco no período (tempo ativo, teclas,
//! cliques) e o painel com os detalhes da aplicação selecionada.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;

use windows_sys::Win32::Foundation::HWND;

use super::format;
use super::list::{self, Group, row};
use crate::db::{AppTotal, Db, PeriodStart};
use crate::foreground::NO_APP;

/// (título, alinhada à direita)
pub const COLUMNS: [(&str, bool); 5] =
    [("Aplicação", false), ("Tempo ativo", true), ("% do tempo", true), ("Teclas", true), ("Cliques", true)];
/// Largura relativa de cada coluna.
pub const WEIGHTS: [f32; 5] = [0.40, 0.18, 0.14, 0.14, 0.14];

#[derive(Default)]
struct Data {
    start: Option<PeriodStart>,
    /// Pela ordem em que estão na lista.
    apps: Vec<AppTotal>,
    total_ms: i64,
    excluded: Vec<String>,
}

thread_local! {
    static DATA: RefCell<Data> = RefCell::new(Data::default());
    /// Coluna e sentido (descendente?). Por omissão: tempo ativo, do maior para o menor.
    static SORT: Cell<(usize, bool)> = const { Cell::new((1, true)) };
    /// Aplicação selecionada, pelo nome: sobrevive a mudar de período ou de ordem.
    static SELECTED: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Enquanto a lista é preenchida, as notificações de seleção são ignoradas.
    static FILLING: Cell<bool> = const { Cell::new(false) };
}

/// Nome a mostrar: "(nenhuma)" é quando nenhuma janela tinha o foco (ambiente de trabalho,
/// ecrã de bloqueio).
fn display_name(exe: &str) -> &str {
    if exe == NO_APP { "(sem janela em foco)" } else { exe }
}

/// Lê os dados do período, preenche a lista e devolve o painel.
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
            // "% do tempo" ordena como o tempo ativo.
            1 | 2 => a.active_ms.cmp(&b.active_ms),
            3 => a.keys.cmp(&b.keys),
            _ => a.clicks.cmp(&b.clicks),
        };
        let order = if descending { order.reverse() } else { order };
        // Empates sempre pela mesma ordem, para a lista não "saltar".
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

/// Clique num cabeçalho: a mesma coluna inverte o sentido; uma nova começa do maior para o
/// menor (o nome começa de A a Z).
pub fn on_column_click(list: HWND, column: usize) {
    let (current, descending) = SORT.get();
    let sort_by = if column == current { (column, !descending) } else { (column, column != 0) };
    SORT.set(sort_by);
    DATA.with_borrow_mut(|d| sort(&mut d.apps, sort_by.0, sort_by.1));
    fill(list);
}

/// A seleção da lista mudou. Devolve `true` se o painel tem de ser atualizado.
pub fn on_selection_changed(list: HWND) -> bool {
    if FILLING.get() {
        return false;
    }
    let exe = list::selected(list).and_then(|i| DATA.with_borrow(|d| d.apps.get(i).map(|a| a.exe.clone())));
    let changed = SELECTED.with_borrow(|s| *s != exe);
    SELECTED.set(exe);
    changed
}

/// Linhas do painel com os dados já lidos.
pub fn panel(db: &Db) -> Vec<Group> {
    DATA.with_borrow(|d| {
        let mut groups = Vec::new();
        let selected = SELECTED.with_borrow(|s| s.clone());
        if let Some(a) = selected.and_then(|exe| d.apps.iter().find(|a| a.exe == exe)) {
            groups.push(app_group(db, d, a));
        }

        let top = d.apps.iter().max_by_key(|a| a.active_ms);
        groups.push(Group {
            title: "Resumo".into(),
            rows: vec![
                row("Aplicações usadas", format::int(d.apps.len() as i64)),
                row("Tempo ativo total", format::duration(d.total_ms)),
                row("Mais usada", top.map_or("—".into(), |a| display_name(&a.exe).to_string())),
            ],
        });
        if groups.len() == 1 && !d.apps.is_empty() {
            groups.push(Group {
                title: "Detalhes".into(),
                rows: vec![row("Clica numa aplicação", String::new())],
            });
        }
        groups
    })
}

fn app_group(db: &Db, d: &Data, a: &AppTotal) -> Group {
    let minutes = a.active_ms as f64 / 60_000.0;
    let per_minute = |n: i64| {
        if minutes >= 1.0 { format!("{:.1}", n as f64 / minutes).replace('.', ",") } else { "—".into() }
    };
    let best = d.start.and_then(|s| db.app_best_day(&a.exe, s).ok().flatten());
    // Nas apps da lista de exclusão as teclas não são contadas: 0 não quer dizer "não escreveste".
    let excluded = d.excluded.contains(&a.exe);

    Group {
        title: display_name(&a.exe).to_string(),
        rows: vec![
            row("Tempo ativo", format::duration(a.active_ms)),
            row("Do tempo total", format::percent(a.active_ms, d.total_ms)),
            row("Teclas", if excluded { "não contadas".into() } else { format::int(a.keys) }),
            row("Cliques", format::int(a.clicks)),
            row("Teclas por minuto", if excluded { "—".into() } else { per_minute(a.keys) }),
            row("Cliques por minuto", per_minute(a.clicks)),
            row("Dias em que foi usada", format::int(a.days)),
            row("Média por dia usada", format::duration(a.active_ms / a.days.max(1))),
            row("Último dia", format::day(a.last_day)),
            row(
                "Dia com mais uso",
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
        // Empate no tempo: desempata pelo nome.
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
        assert_eq!(display_name(NO_APP), "(sem janela em foco)");
        assert_eq!(display_name("code.exe"), "code.exe");
    }
}
