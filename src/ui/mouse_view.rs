//! Vista Rato: heatmap dos cliques por cima dos contornos dos monitores e as linhas do
//! painel (resumo, cliques por botão e por monitor).
//!
//! Os cliques estão gravados em células de 16 px. A grelha é suavizada (blur de caixa, duas
//! passagens ≈ gaussiana) e desenhada com interpolação bilinear num bitmap com transparência,
//! por isso o resultado é uma "mancha" contínua em vez de quadradinhos.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DT_LEFT, DeleteDC, DeleteObject, HDC,
    HFONT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};

use super::draw::{self, LegendScale};
use super::list::{Group, row};
use super::monitors::{self, Monitor};
use super::{format, heat, px};
use crate::aggregator::CLICK_BIN_PX as BIN;
use crate::db::{Db, MouseTotals, PeriodStart};

/// (nome no combo, botões incluídos: 0 esquerdo, 1 direito, 2 meio, 3–4 laterais)
pub const FILTERS: [(&str, &[u8]); 5] = [
    ("Todos", &[0, 1, 2, 3, 4]),
    ("Esquerdo", &[0]),
    ("Direito", &[1]),
    ("Meio", &[2]),
    ("Laterais", &[3, 4]),
];

/// Raio do blur, em células de 16 px, e número de passagens.
const BLUR_RADIUS: usize = 2;
const BLUR_PASSES: usize = 2;
/// Abaixo disto (em "cliques por célula", com um clique isolado = 1) fica transparente:
/// corta a cauda do blur.
const MIN_DENSITY: f32 = 0.15;
/// Intervalo de densidade em que o alfa vai de 0 até ao valor da escala.
const FADE_RANGE: f32 = 0.45;
const MONITOR_BORDER: u32 = 0xc8c8c8;

/// Grelha de células que cobre os monitores e todos os cliques do período.
struct Grid {
    /// Célula do canto superior esquerdo.
    x0: i32,
    y0: i32,
    w: usize,
    h: usize,
    raw: Vec<f32>,
    smooth: Vec<f32>,
    max: f32,
}

impl Grid {
    fn build(cells: &HashMap<(i32, i32), i64>, monitors: &[Monitor]) -> Option<Grid> {
        let mut bounds: Option<(i32, i32, i32, i32)> = None;
        let mut extend = |x0: i32, y0: i32, x1: i32, y1: i32| {
            bounds = Some(match bounds {
                None => (x0, y0, x1, y1),
                Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x1), d.max(y1)),
            });
        };
        for m in monitors {
            let r = m.rect;
            extend(
                r.left.div_euclid(BIN),
                r.top.div_euclid(BIN),
                (r.right + BIN - 1).div_euclid(BIN),
                (r.bottom + BIN - 1).div_euclid(BIN),
            );
        }
        for &(bx, by) in cells.keys() {
            extend(bx, by, bx + 1, by + 1);
        }
        let (x0, y0, x1, y1) = bounds?;
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        // Proteção contra dados absurdos (ex.: coordenadas estragadas): ~ 32k × 32k px.
        if w == 0 || h == 0 || w * h > 4_000_000 {
            return None;
        }

        let mut raw = vec![0.0f32; w * h];
        for (&(bx, by), &n) in cells {
            raw[(by - y0) as usize * w + (bx - x0) as usize] += n as f32;
        }
        let mut smooth = raw.clone();
        for _ in 0..BLUR_PASSES {
            smooth = box_blur(&smooth, w, h, BLUR_RADIUS);
        }
        // Com duas passagens, um clique isolado fica com 1/(2r+1)² no centro: normaliza para 1.
        let k = ((2 * BLUR_RADIUS + 1) * (2 * BLUR_RADIUS + 1)) as f32;
        smooth.iter_mut().for_each(|v| *v *= k);
        let max = smooth.iter().copied().fold(0.0, f32::max);
        Some(Grid { x0, y0, w, h, raw, smooth, max })
    }

    /// Interpolação bilinear; `gx`/`gy` em células a partir do canto (o centro da célula i
    /// está em i + 0,5).
    fn sample(&self, gx: f32, gy: f32) -> f32 {
        let (u, v) = (gx - 0.5, gy - 0.5);
        let (i, j) = (u.floor() as isize, v.floor() as isize);
        let (fx, fy) = (u - i as f32, v - j as f32);
        let at = |x: isize, y: isize| {
            if x < 0 || y < 0 || x >= self.w as isize || y >= self.h as isize {
                0.0
            } else {
                self.smooth[y as usize * self.w + x as usize]
            }
        };
        let top = at(i, j) * (1.0 - fx) + at(i + 1, j) * fx;
        let bottom = at(i, j + 1) * (1.0 - fx) + at(i + 1, j + 1) * fx;
        top * (1.0 - fy) + bottom * fy
    }

    /// Cliques reais nas células à volta de (cx, cy), num quadrado de lado 2r+1.
    fn raw_around(&self, cx: i32, cy: i32, r: i32) -> i64 {
        let mut total = 0.0;
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                let (gx, gy) = (x - self.x0, y - self.y0);
                if gx >= 0 && gy >= 0 && (gx as usize) < self.w && (gy as usize) < self.h {
                    total += self.raw[gy as usize * self.w + gx as usize];
                }
            }
        }
        total as i64
    }
}

/// Blur de caixa separável (horizontal e depois vertical).
fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let norm = 1.0 / (2 * r + 1) as f32;
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
            tmp[y * w + x] = src[y * w + a..=y * w + b].iter().sum::<f32>() * norm;
        }
    }
    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
        for x in 0..w {
            out[y * w + x] = (a..=b).map(|yy| tmp[yy * w + x]).sum::<f32>() * norm;
        }
    }
    out
}

#[derive(Default)]
struct Data {
    rows: Vec<(u8, i32, i32, i64)>,
    totals: MouseTotals,
    monitors: Vec<Monitor>,
    mm_per_px: f64,
    grid: Option<Grid>,
    /// Cliques do filtro atual por monitor, os que caem fora deles e o total.
    per_monitor: Vec<i64>,
    outside: i64,
    filtered_total: i64,
}

/// Onde o ecrã virtual ficou no último desenho.
#[derive(Clone, Copy)]
struct Geometry {
    ox: f32,
    oy: f32,
    /// Píxeis da área por píxel do ecrã.
    scale: f32,
    /// Canto do ecrã virtual que corresponde a (ox, oy).
    sx0: f32,
    sy0: f32,
    w: f32,
    h: f32,
}

thread_local! {
    static DATA: RefCell<Data> = RefCell::new(Data::default());
    static FILTER: Cell<usize> = const { Cell::new(0) };
    static GEOMETRY: Cell<Option<Geometry>> = const { Cell::new(None) };
    /// Posição do rato na área do visual, se estiver por cima do ecrã desenhado.
    static HOVER: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}

pub fn filter() -> usize {
    FILTER.get()
}

/// Muda o filtro de botões sem voltar a ler a base de dados.
pub fn set_filter(index: usize) {
    FILTER.set(index.min(FILTERS.len() - 1));
    DATA.with_borrow_mut(rebuild);
}

/// Lê os dados do período e devolve o painel.
pub fn reload(db: &Db, start: PeriodStart) -> rusqlite::Result<Vec<Group>> {
    let mut d = Data {
        rows: db.click_bins(start)?,
        totals: db.mouse_totals(start)?,
        monitors: monitors::list(),
        mm_per_px: monitors::mm_per_px(),
        ..Data::default()
    };
    rebuild(&mut d);
    DATA.set(d);
    Ok(panel())
}

/// Aplica o filtro de botões: células, contagens por monitor e a grelha suavizada.
fn rebuild(d: &mut Data) {
    let buttons = FILTERS[FILTER.get()].1;
    let mut cells: HashMap<(i32, i32), i64> = HashMap::new();
    for &(b, bx, by, n) in &d.rows {
        if buttons.contains(&b) {
            *cells.entry((bx, by)).or_default() += n;
        }
    }

    d.per_monitor = vec![0; d.monitors.len()];
    d.outside = 0;
    for (&(bx, by), &n) in &cells {
        let (x, y) = (bx * BIN + BIN / 2, by * BIN + BIN / 2);
        let r = |m: &Monitor| x >= m.rect.left && x < m.rect.right && y >= m.rect.top && y < m.rect.bottom;
        match d.monitors.iter().position(r) {
            Some(i) => d.per_monitor[i] += n,
            None => d.outside += n,
        }
    }
    d.filtered_total = cells.values().sum();
    d.grid = Grid::build(&cells, &d.monitors);
}

fn monitor_name(index: usize, m: &Monitor) -> String {
    format!("Monitor {}{}", index + 1, if m.primary { " (principal)" } else { "" })
}

/// Linhas do painel com os dados já lidos.
pub fn panel() -> Vec<Group> {
    DATA.with_borrow(|d| {
        let t = &d.totals;
        let all_clicks: i64 = t.clicks.iter().sum();
        let with_pct = |n: i64, total: i64| format!("{} · {}", format::int(n), format::percent(n, total));

        let mut groups = vec![Group {
            title: "Resumo".into(),
            rows: vec![
                row("Cliques", format::int(all_clicks)),
                row("Distância do rato", format::metres(t.distance_px * d.mm_per_px / 1000.0)),
                row("Scroll (cliques de roda)", format::int(t.scroll_ticks.round() as i64)),
            ],
        }];

        let [left, right, middle, x1, x2] = t.clicks;
        groups.push(Group {
            title: "Cliques por botão".into(),
            rows: [("Esquerdo", left), ("Direito", right), ("Meio", middle), ("Laterais", x1 + x2)]
                .iter()
                .map(|&(name, n)| row(name, with_pct(n, all_clicks)))
                .collect(),
        });

        let mut rows: Vec<Vec<String>> = d
            .monitors
            .iter()
            .zip(&d.per_monitor)
            .enumerate()
            .map(|(i, (m, &n))| row(&monitor_name(i, m), with_pct(n, d.filtered_total)))
            .collect();
        if d.outside > 0 {
            rows.push(row("Fora dos monitores atuais", with_pct(d.outside, d.filtered_total)));
        }
        let filter = FILTERS[FILTER.get()].0.to_lowercase();
        groups.push(Group { title: format!("Por monitor ({filter})"), rows });
        groups
    })
}

/// Atualiza a posição do rato. Devolve `true` se for preciso redesenhar.
pub fn on_mouse_move(x: i32, y: i32) -> bool {
    let inside = GEOMETRY.get().is_some_and(|g| {
        let (fx, fy) = (x as f32 - g.ox, y as f32 - g.oy);
        fx >= 0.0 && fy >= 0.0 && fx < g.w && fy < g.h
    });
    let hover = inside.then_some((x, y));
    let changed = hover != HOVER.get();
    HOVER.set(hover);
    changed
}

pub fn on_mouse_leave() -> bool {
    HOVER.replace(None).is_some()
}

/// Desenha os monitores, a mancha de cliques, a legenda e o tooltip em `hdc`.
pub fn paint(hdc: HDC, rc: &RECT, ui_font: HFONT, log: bool) {
    let pad = px(16) as f32;
    let legend_h = px(52) as f32;
    let avail_w = rc.right as f32 - 2.0 * pad;
    let avail_h = rc.bottom as f32 - 2.0 * pad - legend_h;

    DATA.with_borrow(|d| unsafe {
        SelectObject(hdc, ui_font);
        SetBkMode(hdc, TRANSPARENT as i32);
        let Some(g) = d.grid.as_ref().filter(|_| avail_w > 0.0 && avail_h > 0.0) else {
            GEOMETRY.set(None);
            draw::legend(hdc, pad as i32, pad as i32, "Sem cliques", None, "Sem monitores nem cliques para mostrar");
            return;
        };

        let (sw, sh) = ((g.w as i32 * BIN) as f32, (g.h as i32 * BIN) as f32);
        let scale = (avail_w / sw).min(avail_h / sh);
        let geo = Geometry {
            ox: ((rc.right as f32 - sw * scale) / 2.0).round(),
            oy: (pad + (avail_h - sh * scale) / 2.0).round(),
            scale,
            sx0: (g.x0 * BIN) as f32,
            sy0: (g.y0 * BIN) as f32,
            w: (sw * scale).round(),
            h: (sh * scale).round(),
        };
        GEOMETRY.set(Some(geo));
        let to_canvas = |r: RECT| RECT {
            left: (geo.ox + (r.left as f32 - geo.sx0) * scale).round() as i32,
            top: (geo.oy + (r.top as f32 - geo.sy0) * scale).round() as i32,
            right: (geo.ox + (r.right as f32 - geo.sx0) * scale).round() as i32,
            bottom: (geo.oy + (r.bottom as f32 - geo.sy0) * scale).round() as i32,
        };

        // Monitores: fundo neutro com contorno; a mancha vai por cima.
        for m in &d.monitors {
            let r = to_canvas(m.rect);
            draw::fill(hdc, &r, MONITOR_BORDER);
            draw::fill(hdc, &RECT { left: r.left + 1, top: r.top + 1, right: r.right - 1, bottom: r.bottom - 1 }, heat::ZERO);
        }
        heat_layer(hdc, g, geo, log);

        // Nomes dos monitores por cima de tudo, no canto, com fundo para se lerem sobre a mancha.
        for (i, m) in d.monitors.iter().enumerate() {
            let r = to_canvas(m.rect);
            let name = monitor_name(i, m);
            let w = (draw::text_size(hdc, &name).cx + px(12)).min(r.right - r.left - px(2));
            let label = RECT { left: r.left + px(1), top: r.top + px(1), right: r.left + px(1) + w, bottom: r.top + px(22) };
            draw::fill(hdc, &label, heat::ZERO);
            SetTextColor(hdc, heat::rgb(heat::TEXT_SECONDARY));
            draw::text(hdc, &name, &RECT { left: label.left + px(6), ..label }, DT_LEFT);
        }

        let scale_labels = (g.max > 0.0).then(|| LegendScale {
            left: "menos".into(),
            mid: String::new(),
            right: "mais cliques".into(),
            log,
        });
        let legend_y = (geo.oy + geo.h) as i32 + px(14);
        draw::legend(hdc, geo.ox as i32, legend_y, "Sem cliques", scale_labels, "Sem cliques neste período");

        if let Some((mx, my)) = HOVER.get() {
            let sx = geo.sx0 + (mx as f32 - geo.ox) / scale;
            let sy = geo.sy0 + (my as f32 - geo.oy) / scale;
            let (cx, cy) = ((sx as i32).div_euclid(BIN), (sy as i32).div_euclid(BIN));
            // Zona de 3×3 células (48×48 px) à volta do rato.
            let n = g.raw_around(cx, cy, 1);
            let text = match n {
                0 => "Sem cliques nesta zona".to_string(),
                1 => "1 clique nesta zona".to_string(),
                n => format!("{} cliques nesta zona", format::int(n)),
            };
            draw::tooltip(hdc, rc, mx, my, &text);
        }
    });
}

/// A mancha: cada píxel da área amostra a grelha suavizada e fica com a cor da escala e um
/// alfa que cresce com a densidade.
unsafe fn heat_layer(hdc: HDC, g: &Grid, geo: Geometry, log: bool) {
    let (w, h) = (geo.w as i32, geo.h as i32);
    if g.max <= 0.0 || w <= 0 || h <= 0 {
        return;
    }
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // de cima para baixo
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            },
            ..std::mem::zeroed()
        };
        let mem = CreateCompatibleDC(hdc);
        let mut bits = ptr::null_mut();
        let dib = CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
        if dib.is_null() || bits.is_null() {
            DeleteDC(mem);
            return;
        }
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        let cells_per_px = 1.0 / (geo.scale * BIN as f32);
        for y in 0..h {
            let gy = (y as f32 + 0.5) * cells_per_px;
            for x in 0..w {
                let v = g.sample((x as f32 + 0.5) * cells_per_px, gy);
                pixels[(y * w + x) as usize] = if v < MIN_DENSITY { 0 } else { premultiplied(v, g.max, log) };
            }
        }

        let old = SelectObject(mem, dib);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        AlphaBlend(hdc, geo.ox as i32, geo.oy as i32, w, h, mem, 0, 0, w, h, blend);
        SelectObject(mem, old);
        DeleteObject(dib);
        DeleteDC(mem);
    }
}

/// Cor da escala com alfa pré-multiplicado (o formato que o `AlphaBlend` espera), em BGRA.
fn premultiplied(v: f32, max: f32, log: bool) -> u32 {
    let t = heat::position_f(v, max, log);
    // O alfa entra suavemente a partir de MIN_DENSITY: sem isto cada mancha tinha uma
    // borda dura.
    let fade = ((v - MIN_DENSITY) / FADE_RANGE).clamp(0.0, 1.0);
    let fade = fade * fade * (3.0 - 2.0 * fade);
    let alpha = (0.3 + 0.7 * t) * fade;
    let a = (alpha * 255.0).round() as u32;
    let c = heat::color(t);
    let ch = |shift: u32| (((c >> shift) & 0xFF) as f32 * alpha).round() as u32;
    (a << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(list: &[((i32, i32), i64)]) -> HashMap<(i32, i32), i64> {
        list.iter().copied().collect()
    }

    #[test]
    fn single_click_peaks_at_one() {
        let g = Grid::build(&cells(&[((5, 5), 1)]), &[]).unwrap();
        assert_eq!((g.x0, g.y0, g.w, g.h), (5, 5, 1, 1));
        // Numa grelha de 1×1 o blur perde quase tudo para fora; com espaço à volta não.
        let monitor = Monitor { rect: RECT { left: 0, top: 0, right: 320, bottom: 320 }, primary: true };
        let g = Grid::build(&cells(&[((10, 10), 1)]), &[monitor]).unwrap();
        assert_eq!((g.w, g.h), (20, 20));
        assert!((g.max - 1.0).abs() < 1e-5, "pico {}", g.max);
        // O blur conserva o total quando nada sai da grelha.
        let total: f32 = g.smooth.iter().sum::<f32>() / 25.0;
        assert!((total - 1.0).abs() < 1e-4);
    }

    #[test]
    fn bilinear_sample_hits_cell_centres() {
        let monitor = Monitor { rect: RECT { left: 0, top: 0, right: 160, bottom: 160 }, primary: true };
        let g = Grid::build(&cells(&[((4, 4), 10)]), &[monitor]).unwrap();
        let centre = g.sample(4.5, 4.5);
        assert!((centre - g.smooth[4 * g.w + 4]).abs() < 1e-5);
        // A meio caminho entre duas células é a média das duas.
        let mid = g.sample(5.0, 4.5);
        assert!((mid - (g.smooth[4 * g.w + 4] + g.smooth[4 * g.w + 5]) / 2.0).abs() < 1e-5);
        assert_eq!(g.sample(-3.0, -3.0), 0.0);
    }

    #[test]
    fn bounds_include_clicks_outside_monitors() {
        let monitor = Monitor { rect: RECT { left: 0, top: 0, right: 160, bottom: 160 }, primary: true };
        let g = Grid::build(&cells(&[((-3, 2), 1), ((12, 15), 2)]), &[monitor]).unwrap();
        assert_eq!((g.x0, g.y0), (-3, 0));
        assert_eq!((g.w, g.h), (16, 16));
        assert_eq!(g.raw_around(12, 15, 1), 2);
        assert_eq!(g.raw_around(-3, 2, 0), 1);
    }

    #[test]
    fn premultiplied_alpha() {
        let p = premultiplied(10.0, 10.0, false);
        assert_eq!(p >> 24, 255);
        // Logo acima do limite o alfa é quase zero (borda suave), não um salto.
        assert!(premultiplied(MIN_DENSITY + 0.01, 10.0, false) >> 24 <= 2);
        let faint = premultiplied(0.4, 10.0, false);
        let a = faint >> 24;
        assert!(a > 0);
        // Cada canal pré-multiplicado nunca passa do alfa.
        for shift in [0, 8, 16] {
            assert!((faint >> shift) & 0xFF <= a);
        }
    }
}
