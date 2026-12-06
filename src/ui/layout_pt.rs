//! Teclado PT-PT ISO de 105 teclas (com o numérico), em unidades de tecla.
//!
//! Cada tecla é identificada pelo mesmo `key` que a recolha grava: scan code | 0x100 se for
//! "extended". Como o scan code é a posição física, o heatmap fica certo seja qual for o
//! layout ativo no Windows.

pub struct Key {
    pub id: u16,
    pub label: &'static str,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Largura e altura totais, em unidades de tecla.
pub const WIDTH: f32 = 22.5;
pub const HEIGHT: f32 = 6.5;

/// O Enter ISO tem forma de L: ocupa duas filas e é mais estreito na de baixo.
pub const ISO_ENTER: u16 = 0x1C;
/// Na fila de baixo, o Enter ISO começa este tanto mais à direita.
pub const ISO_ENTER_NOTCH: f32 = 0.25;

const fn k(id: u16, label: &'static str, x: f32, y: f32, w: f32, h: f32) -> Key {
    Key { id, label, x, y, w, h }
}

#[rustfmt::skip]
pub const KEYS: &[Key] = &[
    // Fila das funções
    k(0x001, "Esc", 0.0, 0.0, 1.0, 1.0),
    k(0x03B, "F1", 2.0, 0.0, 1.0, 1.0), k(0x03C, "F2", 3.0, 0.0, 1.0, 1.0),
    k(0x03D, "F3", 4.0, 0.0, 1.0, 1.0), k(0x03E, "F4", 5.0, 0.0, 1.0, 1.0),
    k(0x03F, "F5", 6.5, 0.0, 1.0, 1.0), k(0x040, "F6", 7.5, 0.0, 1.0, 1.0),
    k(0x041, "F7", 8.5, 0.0, 1.0, 1.0), k(0x042, "F8", 9.5, 0.0, 1.0, 1.0),
    k(0x043, "F9", 11.0, 0.0, 1.0, 1.0), k(0x044, "F10", 12.0, 0.0, 1.0, 1.0),
    k(0x057, "F11", 13.0, 0.0, 1.0, 1.0), k(0x058, "F12", 14.0, 0.0, 1.0, 1.0),
    k(0x137, "PrtSc", 15.25, 0.0, 1.0, 1.0), k(0x046, "ScrLk", 16.25, 0.0, 1.0, 1.0),
    k(0x045, "Pause", 17.25, 0.0, 1.0, 1.0),

    // Números
    k(0x029, "\\", 0.0, 1.5, 1.0, 1.0),
    k(0x002, "1", 1.0, 1.5, 1.0, 1.0), k(0x003, "2", 2.0, 1.5, 1.0, 1.0),
    k(0x004, "3", 3.0, 1.5, 1.0, 1.0), k(0x005, "4", 4.0, 1.5, 1.0, 1.0),
    k(0x006, "5", 5.0, 1.5, 1.0, 1.0), k(0x007, "6", 6.0, 1.5, 1.0, 1.0),
    k(0x008, "7", 7.0, 1.5, 1.0, 1.0), k(0x009, "8", 8.0, 1.5, 1.0, 1.0),
    k(0x00A, "9", 9.0, 1.5, 1.0, 1.0), k(0x00B, "0", 10.0, 1.5, 1.0, 1.0),
    k(0x00C, "'", 11.0, 1.5, 1.0, 1.0), k(0x00D, "«", 12.0, 1.5, 1.0, 1.0),
    k(0x00E, "Backspace", 13.0, 1.5, 2.0, 1.0),
    k(0x152, "Ins", 15.25, 1.5, 1.0, 1.0), k(0x147, "Home", 16.25, 1.5, 1.0, 1.0),
    k(0x149, "PgUp", 17.25, 1.5, 1.0, 1.0),
    k(0x145, "Num", 18.5, 1.5, 1.0, 1.0), k(0x135, "/", 19.5, 1.5, 1.0, 1.0),
    k(0x037, "*", 20.5, 1.5, 1.0, 1.0), k(0x04A, "-", 21.5, 1.5, 1.0, 1.0),

    // Q W E R T Y
    k(0x00F, "Tab", 0.0, 2.5, 1.5, 1.0),
    k(0x010, "Q", 1.5, 2.5, 1.0, 1.0), k(0x011, "W", 2.5, 2.5, 1.0, 1.0),
    k(0x012, "E", 3.5, 2.5, 1.0, 1.0), k(0x013, "R", 4.5, 2.5, 1.0, 1.0),
    k(0x014, "T", 5.5, 2.5, 1.0, 1.0), k(0x015, "Y", 6.5, 2.5, 1.0, 1.0),
    k(0x016, "U", 7.5, 2.5, 1.0, 1.0), k(0x017, "I", 8.5, 2.5, 1.0, 1.0),
    k(0x018, "O", 9.5, 2.5, 1.0, 1.0), k(0x019, "P", 10.5, 2.5, 1.0, 1.0),
    k(0x01A, "+", 11.5, 2.5, 1.0, 1.0), k(0x01B, "´", 12.5, 2.5, 1.0, 1.0),
    k(ISO_ENTER, "Enter", 13.5, 2.5, 1.5, 2.0),
    k(0x153, "Del", 15.25, 2.5, 1.0, 1.0), k(0x14F, "End", 16.25, 2.5, 1.0, 1.0),
    k(0x151, "PgDn", 17.25, 2.5, 1.0, 1.0),
    k(0x047, "7", 18.5, 2.5, 1.0, 1.0), k(0x048, "8", 19.5, 2.5, 1.0, 1.0),
    k(0x049, "9", 20.5, 2.5, 1.0, 1.0), k(0x04E, "+", 21.5, 2.5, 1.0, 2.0),

    // A S D F
    k(0x03A, "Caps", 0.0, 3.5, 1.75, 1.0),
    k(0x01E, "A", 1.75, 3.5, 1.0, 1.0), k(0x01F, "S", 2.75, 3.5, 1.0, 1.0),
    k(0x020, "D", 3.75, 3.5, 1.0, 1.0), k(0x021, "F", 4.75, 3.5, 1.0, 1.0),
    k(0x022, "G", 5.75, 3.5, 1.0, 1.0), k(0x023, "H", 6.75, 3.5, 1.0, 1.0),
    k(0x024, "J", 7.75, 3.5, 1.0, 1.0), k(0x025, "K", 8.75, 3.5, 1.0, 1.0),
    k(0x026, "L", 9.75, 3.5, 1.0, 1.0), k(0x027, "Ç", 10.75, 3.5, 1.0, 1.0),
    k(0x028, "º", 11.75, 3.5, 1.0, 1.0), k(0x02B, "~", 12.75, 3.5, 1.0, 1.0),
    k(0x04B, "4", 18.5, 3.5, 1.0, 1.0), k(0x04C, "5", 19.5, 3.5, 1.0, 1.0),
    k(0x04D, "6", 20.5, 3.5, 1.0, 1.0),

    // Z X C V
    k(0x02A, "Shift", 0.0, 4.5, 1.25, 1.0), k(0x056, "<", 1.25, 4.5, 1.0, 1.0),
    k(0x02C, "Z", 2.25, 4.5, 1.0, 1.0), k(0x02D, "X", 3.25, 4.5, 1.0, 1.0),
    k(0x02E, "C", 4.25, 4.5, 1.0, 1.0), k(0x02F, "V", 5.25, 4.5, 1.0, 1.0),
    k(0x030, "B", 6.25, 4.5, 1.0, 1.0), k(0x031, "N", 7.25, 4.5, 1.0, 1.0),
    k(0x032, "M", 8.25, 4.5, 1.0, 1.0), k(0x033, ",", 9.25, 4.5, 1.0, 1.0),
    k(0x034, ".", 10.25, 4.5, 1.0, 1.0), k(0x035, "-", 11.25, 4.5, 1.0, 1.0),
    k(0x036, "Shift", 12.25, 4.5, 2.75, 1.0),
    k(0x148, "↑", 16.25, 4.5, 1.0, 1.0),
    k(0x04F, "1", 18.5, 4.5, 1.0, 1.0), k(0x050, "2", 19.5, 4.5, 1.0, 1.0),
    k(0x051, "3", 20.5, 4.5, 1.0, 1.0), k(0x11C, "Enter", 21.5, 4.5, 1.0, 2.0),

    // Fila de baixo
    k(0x01D, "Ctrl", 0.0, 5.5, 1.25, 1.0), k(0x15B, "Win", 1.25, 5.5, 1.25, 1.0),
    k(0x038, "Alt", 2.5, 5.5, 1.25, 1.0), k(0x039, "Espaço", 3.75, 5.5, 6.25, 1.0),
    k(0x138, "AltGr", 10.0, 5.5, 1.25, 1.0), k(0x15C, "Win", 11.25, 5.5, 1.25, 1.0),
    k(0x15D, "Menu", 12.5, 5.5, 1.25, 1.0), k(0x11D, "Ctrl", 13.75, 5.5, 1.25, 1.0),
    k(0x14B, "←", 15.25, 5.5, 1.0, 1.0), k(0x150, "↓", 16.25, 5.5, 1.0, 1.0),
    k(0x14D, "→", 17.25, 5.5, 1.0, 1.0),
    k(0x052, "0", 18.5, 5.5, 2.0, 1.0), k(0x053, ".", 20.5, 5.5, 1.0, 1.0),
];

pub fn find(id: u16) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.id == id)
}

/// A tecla que está neste ponto (em unidades de tecla), se houver.
pub fn at(x: f32, y: f32) -> Option<&'static Key> {
    KEYS.iter().find(|k| {
        let inside = x >= k.x && x < k.x + k.w && y >= k.y && y < k.y + k.h;
        // Canto em falta do Enter ISO (em baixo à esquerda).
        let notch = k.id == ISO_ENTER && x < k.x + ISO_ENTER_NOTCH && y >= k.y + 1.0;
        inside && !notch
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_consistent() {
        assert_eq!(KEYS.len(), 105);
        for (i, a) in KEYS.iter().enumerate() {
            assert!(a.x >= 0.0 && a.x + a.w <= WIDTH && a.y + a.h <= HEIGHT, "{} fora", a.label);
            for b in &KEYS[i + 1..] {
                assert_ne!(a.id, b.id, "id repetido: {} e {}", a.label, b.label);
                let overlap = a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
                // O Enter ISO e o "~" partilham o retângulo, mas não o L.
                let iso = [a.id, b.id].contains(&ISO_ENTER) && [a.id, b.id].contains(&0x02B);
                assert!(!overlap || iso, "{} sobrepõe {}", a.label, b.label);
            }
        }
    }

    #[test]
    fn hit_test() {
        assert_eq!(at(3.9, 2.9).map(|k| k.label), Some("E"));
        assert_eq!(at(5.0, 6.0).map(|k| k.label), Some("Espaço"));
        // Parte de cima e parte de baixo do Enter ISO; o canto em falta é do "~".
        assert_eq!(at(13.6, 2.6).map(|k| k.id), Some(ISO_ENTER));
        assert_eq!(at(14.5, 4.0).map(|k| k.id), Some(ISO_ENTER));
        assert_eq!(at(13.6, 4.0).map(|k| k.id), Some(0x02B));
        // Espaço entre blocos.
        assert!(at(1.5, 0.5).is_none());
    }
}
