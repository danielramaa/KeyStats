//! Escala de cores dos heatmaps: sequencial de um só tom (rampa azul 100→700, já validada
//! no guia de dataviz), do claro (pouco uso) para o escuro (muito uso). Zero usos fica num
//! cinzento neutro, para não se confundir com "quase zero".

use windows_sys::Win32::Foundation::COLORREF;

/// Passos 100, 150, …, 700 da rampa azul.
const RAMP: [u32; 13] = [
    0xcce3fd, 0xb6d5f8, 0x9dc8f7, 0x84b9f3, 0x6aabf1, 0x519ced, 0x338ced, 0x257de0, 0x2370cd,
    0x1b64be, 0x1757ac, 0x0f4a96, 0x0e3d7e,
];

/// Teclas/células sem nenhum uso.
pub const ZERO: u32 = 0xefefef;
pub const TEXT_PRIMARY: u32 = 0x191919;
pub const TEXT_SECONDARY: u32 = 0x666666;
pub const SURFACE: u32 = 0xffffff;

/// `0xRRGGBB` → COLORREF (`0x00BBGGRR`).
pub fn rgb(hex: u32) -> COLORREF {
    ((hex & 0xFF) << 16) | (hex & 0xFF00) | ((hex >> 16) & 0xFF)
}

/// Posição na escala (0..=1) de um valor > 0. A escala logarítmica evita que uma tecla
/// dominante (o Espaço) deixe todas as outras quase brancas.
pub fn position(value: i64, max: i64, log: bool) -> f32 {
    if value <= 0 || max <= 0 {
        return 0.0;
    }
    let t = if log {
        (value as f64).ln_1p() / (max as f64).ln_1p()
    } else {
        value as f64 / max as f64
    };
    t.clamp(0.0, 1.0) as f32
}

/// Como `position`, para valores contínuos (densidades suavizadas).
pub fn position_f(value: f32, max: f32, log: bool) -> f32 {
    if value <= 0.0 || max <= 0.0 {
        return 0.0;
    }
    let t = if log { value.ln_1p() / max.ln_1p() } else { value / max };
    t.clamp(0.0, 1.0)
}

/// Valor que corresponde a uma posição da escala (para as etiquetas da legenda).
pub fn value_at(t: f32, max: i64, log: bool) -> i64 {
    let v = if log {
        ((max as f64).ln_1p() * t as f64).exp_m1()
    } else {
        max as f64 * t as f64
    };
    v.round() as i64
}

/// Cor `0xRRGGBB` de uma posição da escala, interpolada entre passos da rampa.
pub fn color(t: f32) -> u32 {
    let pos = t.clamp(0.0, 1.0) * (RAMP.len() - 1) as f32;
    let i = (pos.floor() as usize).min(RAMP.len() - 2);
    let f = pos - i as f32;
    let (a, b) = (RAMP[i], RAMP[i + 1]);
    let channel = |shift: u32| {
        let (ca, cb) = (((a >> shift) & 0xFF) as f32, ((b >> shift) & 0xFF) as f32);
        ((ca + (cb - ca) * f).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Cor do texto por cima de um fundo: a que tiver mais contraste (escuro ou branco).
pub fn text_on(bg: u32) -> u32 {
    let l = luminance(bg);
    let dark = (l + 0.05) / (luminance(TEXT_PRIMARY) + 0.05);
    let light = 1.05 / (l + 0.05);
    if dark >= light { TEXT_PRIMARY } else { SURFACE }
}

/// Luminância relativa (WCAG) de `0xRRGGBB`.
fn luminance(hex: u32) -> f32 {
    let lin = |c: u32| {
        let c = c as f32 / 255.0;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin((hex >> 16) & 0xFF) + 0.7152 * lin((hex >> 8) & 0xFF) + 0.0722 * lin(hex & 0xFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_of_the_ramp() {
        assert_eq!(color(0.0), 0xcce3fd);
        assert_eq!(color(1.0), 0x0e3d7e);
        assert_eq!(color(0.5), RAMP[6]);
    }

    #[test]
    fn positions() {
        assert_eq!(position(0, 100, true), 0.0);
        assert_eq!(position(100, 100, true), 1.0);
        assert_eq!(position(50, 100, false), 0.5);
        // Em log, metade do máximo fica bem acima de 0,5.
        assert!(position(50, 100, true) > 0.8);
        assert_eq!(value_at(1.0, 1000, true), 1000);
        assert_eq!(value_at(0.5, 1000, false), 500);
    }

    #[test]
    fn readable_text() {
        assert_eq!(text_on(0xcce3fd), TEXT_PRIMARY);
        assert_eq!(text_on(0x0e3d7e), SURFACE);
        assert_eq!(text_on(ZERO), TEXT_PRIMARY);
    }

    #[test]
    fn colorref_is_bgr() {
        assert_eq!(rgb(0x112233), 0x332211);
    }
}
