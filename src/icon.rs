//! Ícone da bandeja desenhado em código: um teclado estilizado, azul a recolher e cinzento
//! em pausa. O ícone definitivo (.ico) fica para a fase 9.

use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON,
};

const BODY_ACTIVE: u32 = 0xFF2F_6FDE;
const BODY_PAUSED: u32 = 0xFF80_8080;
const KEY: u32 = 0xFFFF_FFFF;

/// Cria o ícone ao tamanho dos ícones pequenos do sistema (depende do DPI).
pub fn make(paused: bool) -> HICON {
    make_sized(unsafe { GetSystemMetrics(SM_CXSMICON) }, paused)
}

pub fn make_sized(size: i32, paused: bool) -> HICON {
    let size = size.clamp(16, 256) as usize;
    let px = pixels(size, paused);
    // Máscara monocromática vazia: a transparência vem do canal alfa. Linhas alinhadas a 16 bits.
    let mask = vec![0u8; size.div_ceil(16) * 2 * size];
    unsafe {
        let color = CreateBitmap(size as i32, size as i32, 1, 32, px.as_ptr().cast());
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, mask.as_ptr().cast());
        let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

/// Píxeis ARGB, linha a linha a partir do topo.
///
/// O desenho é feito numa grelha de píxeis inteiros calculada para cada tamanho, para as
/// teclas não se colarem nos tamanhos pequenos (16 e 20 px).
pub fn pixels(size: usize, paused: bool) -> Vec<u32> {
    let body = if paused { BODY_PAUSED } else { BODY_ACTIVE };
    let key_w = (size / 8).max(1);
    let gap = (size / 16).max(1);
    let row_h = ((size + 4) / 12).max(1);
    let pad = (size / 8).max(2);

    // Duas filas de 4 teclas e a barra de espaço, centradas.
    let span = 4 * key_w + 3 * gap;
    let left = (size - span) / 2;
    let body_h = 3 * row_h + 2 * gap + 2 * pad;
    let top = (size - body_h) / 2;

    let mut px = vec![0u32; size * size];
    let mut fill = |x0: usize, y0: usize, w: usize, h: usize, color: u32| {
        for y in y0..y0 + h {
            px[y * size + x0..y * size + x0 + w].fill(color);
        }
    };

    fill(0, top, size, body_h, body);
    let mut y = top + pad;
    for _ in 0..2 {
        for k in 0..4 {
            fill(left + k * (key_w + gap), y, key_w, row_h, KEY);
        }
        y += row_h + gap;
    }
    let space_x = left + key_w + gap;
    fill(space_x, y, size - 2 * space_x, row_h, KEY);

    // Cantos arredondados: corta os píxeis junto a cada canto do corpo.
    let r = (size / 10).max(1);
    let bottom = top + body_h - 1;
    for dy in 0..r {
        for dx in 0..r - dy {
            for (x, y) in [(dx, top + dy), (size - 1 - dx, top + dy), (dx, bottom - dy), (size - 1 - dx, bottom - dy)] {
                px[y * size + x] = 0;
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape() {
        for size in [16, 20, 24, 32] {
            let px = pixels(size, false);
            let at = |x: usize, y: usize| px[y * size + x];
            // Cantos transparentes, teclas brancas e corpo azul.
            assert_eq!(at(0, 0), 0);
            assert_eq!(at(size - 1, size - 1), 0);
            assert!(px.contains(&KEY), "{size}px sem teclas");
            assert!(px.contains(&BODY_ACTIVE));
            assert!(!pixels(size, true).contains(&BODY_ACTIVE));
        }
    }

    /// Escreve os píxeis em ficheiros .raw para inspeção visual:
    /// `KEYSTATS_ICON_DUMP=<pasta> cargo test dump_icons -- --ignored`
    #[test]
    #[ignore]
    fn dump_icons() {
        let dir = std::env::var("KEYSTATS_ICON_DUMP").expect("KEYSTATS_ICON_DUMP");
        for size in [16, 20, 24, 32] {
            for paused in [false, true] {
                let bytes: Vec<u8> = pixels(size, paused).iter().flat_map(|p| p.to_le_bytes()).collect();
                let name = format!("icon-{size}-{}.raw", if paused { "paused" } else { "active" });
                std::fs::write(std::path::Path::new(&dir).join(name), bytes).unwrap();
            }
        }
    }
}
