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

/// Ficheiro .ico com estes tamanhos, em BMP de 32 bits (com alfa). Só usado para gerar
/// `res/app.ico` (ver o teste `write_app_icon`).
#[cfg(test)]
pub fn ico_bytes(sizes: &[usize]) -> Vec<u8> {
    let image = |size: usize| {
        let mask_row = size.div_ceil(32) * 4;
        let mut out = Vec::new();
        // BITMAPINFOHEADER: a altura conta a imagem e a máscara, por isso é o dobro.
        for v in [40u32, size as u32, size as u32 * 2] {
            out.extend(v.to_le_bytes());
        }
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        for v in [0u32, (size * size * 4 + mask_row * size) as u32, 0, 0, 0, 0] {
            out.extend(v.to_le_bytes());
        }
        // Píxeis de baixo para cima; 0xAARRGGBB em little endian já é BGRA.
        let px = pixels(size, false);
        for row in px.chunks(size).rev() {
            for p in row {
                out.extend(p.to_le_bytes());
            }
        }
        // Máscara AND: 1 onde é transparente (para leitores antigos que ignoram o alfa).
        for row in px.chunks(size).rev() {
            let mut bits = vec![0u8; mask_row];
            for (x, p) in row.iter().enumerate() {
                if p >> 24 == 0 {
                    bits[x / 8] |= 0x80 >> (x % 8);
                }
            }
            out.extend(bits);
        }
        out
    };

    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| image(s)).collect();
    let mut out = Vec::new();
    for v in [0u16, 1, sizes.len() as u16] {
        out.extend(v.to_le_bytes());
    }
    let mut offset = 6 + 16 * sizes.len();
    for (&size, data) in sizes.iter().zip(&images) {
        // 256 escreve-se como 0.
        let dim = if size >= 256 { 0 } else { size as u8 };
        out.extend([dim, dim, 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((offset as u32).to_le_bytes());
        offset += data.len();
    }
    for data in images {
        out.extend(data);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP_ICON_SIZES: [usize; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

    #[test]
    fn ico_structure() {
        let ico = ico_bytes(&[16, 256]);
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 2, 0]);
        // 1.ª entrada: 16×16; 2.ª: 256 escrito como 0.
        assert_eq!(&ico[6..8], &[16, 16]);
        assert_eq!(&ico[22..24], &[0, 0]);
        let size16 = u32::from_le_bytes(ico[14..18].try_into().unwrap()) as usize;
        assert_eq!(size16, 40 + 16 * 16 * 4 + 4 * 16);
        let offset2 = u32::from_le_bytes(ico[34..38].try_into().unwrap()) as usize;
        assert_eq!(offset2, 6 + 32 + size16);
        assert_eq!(ico.len(), offset2 + 40 + 256 * 256 * 4 + 32 * 256);
    }

    /// Regenera `res/app.ico` (o ícone do .exe): `cargo test write_app_icon -- --ignored`
    #[test]
    #[ignore]
    fn write_app_icon() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("res").join("app.ico");
        std::fs::write(path, ico_bytes(&APP_ICON_SIZES)).unwrap();
    }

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
