//! Paletas de colores. Cada una sale de un SVG con dos familias de cuatro tonos; aquí se
//! guardan los ocho tonos y de ellos se calcula el color de cada parte de la app.

use egui::Color32;
use std::cell::Cell;

/// Color de cada parte de la interfaz.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub light: bool,
    pub bg: Color32,
    pub sidebar: Color32,
    pub window: Color32,
    pub field: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub selection: Color32,
    pub banner: Color32,
    pub accent: Color32,
    /// Texto encima de `accent`.
    pub on_accent: Color32,
    /// Segundo color: marca lo que está sonando.
    pub playing: Color32,
    pub text: Color32,
    pub muted: Color32,
}

pub const DANGER: Color32 = rgb(0xb83a48);

pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    /// Tonos originales, para la muestra de Ajustes.
    pub swatches: [u32; 8],
    light: bool,
    bg: u32,
    sidebar: u32,
    accent: u32,
    playing: u32,
}

const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

#[rustfmt::skip]
pub const PALETTES: [Palette; 13] = [
    Palette { id: "micromusic", name: "MicroMusic", light: false,
        swatches: [0x0e0d14, 0x15141c, 0x302c42, 0x5a3ecc, 0x6a4be8, 0xa088ff, 0xffb454, 0xf6f1e6],
        bg: 0x15141c, sidebar: 0x0e0d14, accent: 0xa088ff, playing: 0xffb454 },
    Palette { id: "pink-salmon", name: "Pink Salmon · Scarpa Flow", light: false,
        swatches: [0xfba4b1, 0xe27c8a, 0xca5e6c, 0xb24350, 0x67656e, 0x56545c, 0x49474f, 0x3d3b42],
        bg: 0x2b2a2f, sidebar: 0x1f1e22, accent: 0xe27c8a, playing: 0xfba4b1 },
    Palette { id: "alabaster", name: "Alabaster · Fountain Blue", light: true,
        swatches: [0xfafafa, 0xe5e5e5, 0xd1d1d1, 0xb7b7b7, 0x45cad0, 0x1ea7ae, 0x068d95, 0x05757c],
        bg: 0xfafafa, sidebar: 0xe5e5e5, accent: 0x068d95, playing: 0x05757c },
    Palette { id: "regal-blue", name: "Regal Blue · Caribbean Green", light: false,
        swatches: [0x3e81a5, 0x265d85, 0x10426d, 0x03315d, 0x44f3ce, 0x0cca9d, 0x03ac81, 0x028e68],
        bg: 0x03315d, sidebar: 0x022443, accent: 0x0cca9d, playing: 0x44f3ce },
    Palette { id: "bunting", name: "Bunting · Robin's Egg Blue", light: false,
        swatches: [0x364376, 0x273162, 0x1c2453, 0x141b49, 0x3ae7ec, 0x16d2d8, 0x05b2b8, 0x049399],
        bg: 0x141b49, sidebar: 0x0e1334, accent: 0x16d2d8, playing: 0x3ae7ec },
    Palette { id: "vista-blue", name: "Vista Blue · Violet Red", light: false,
        swatches: [0x9be1c2, 0x85cead, 0x65b28d, 0x46956e, 0xff72ae, 0xff468f, 0xea206b, 0xce0048],
        bg: 0x15302a, sidebar: 0x0e211d, accent: 0xff468f, playing: 0x9be1c2 },
    Palette { id: "grain-brown", name: "Grain Brown · Mandy", light: true,
        swatches: [0xf8e9cd, 0xe3d2b4, 0xc4b08f, 0xa68e6c, 0xe96d81, 0xcf4d60, 0xb93648, 0xa02232],
        bg: 0xf8e9cd, sidebar: 0xe3d2b4, accent: 0xb93648, playing: 0xa02232 },
    Palette { id: "mandy", name: "Mandy · White Lilac", light: true,
        swatches: [0xe2677d, 0xc8485d, 0xb23447, 0x9a2031, 0xf9fafd, 0xe2e4eb, 0xcccfd9, 0xaeb2c1],
        bg: 0xf9fafd, sidebar: 0xe2e4eb, accent: 0xc8485d, playing: 0x9a2031 },
    Palette { id: "blush", name: "Blush · Bossanova", light: false,
        swatches: [0xdd6d98, 0xc34f78, 0xad3b61, 0x95284a, 0x7e4382, 0x643069, 0x512256, 0x45194a],
        bg: 0x391540, sidebar: 0x290e2d, accent: 0xdd6d98, playing: 0xdd6d98 },
    Palette { id: "cabaret", name: "Cabaret · Jade", light: false,
        swatches: [0xf05d8c, 0xd63b69, 0xbf234e, 0xa60831, 0x4bd592, 0x26b269, 0x089749, 0x077d3a],
        bg: 0x3a0818, sidebar: 0x280510, accent: 0xf05d8c, playing: 0x4bd592 },
    Palette { id: "shark", name: "Shark · Piper", light: false,
        swatches: [0x44464b, 0x34363b, 0x292a2f, 0x222227, 0xf39653, 0xd67132, 0xbb571e, 0x9f3b09],
        bg: 0x222227, sidebar: 0x18181c, accent: 0xd67132, playing: 0xf39653 },
    Palette { id: "caribbean-green", name: "Caribbean Green · Bright Gray", light: false,
        swatches: [0x31eac7, 0x0dd4ad, 0x03b48f, 0x029474, 0x727484, 0x565767, 0x424351, 0x353643],
        bg: 0x353643, sidebar: 0x26262f, accent: 0x0dd4ad, playing: 0x31eac7 },
    Palette { id: "aquamarine", name: "Aquamarine Blue · Fuchsia Blue", light: false,
        swatches: [0x81edf2, 0x68dadf, 0x40bec3, 0x0a9da5, 0xa071d2, 0x8756bb, 0x7444a7, 0x623592],
        bg: 0x2a1740, sidebar: 0x1d102d, accent: 0xa071d2, playing: 0x81edf2 },
];

/// La paleta con ese id, o la original si no existe.
pub fn find(id: &str) -> &'static Palette {
    PALETTES.iter().find(|p| p.id == id).unwrap_or(&PALETTES[0])
}

/// Mezcla `t` partes de `b` en `a` (0 = a, 1 = b).
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Contraste WCAG entre dos colores (1 a 21).
fn contrast(a: Color32, b: Color32) -> f32 {
    let lum = |c: Color32| {
        let f = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    };
    let (a, b) = (lum(a) + 0.05, lum(b) + 0.05);
    if a > b { a / b } else { b / a }
}

/// Acerca `color` a `text` lo justo para tener ese contraste mínimo sobre cada fondo.
fn legible(color: Color32, text: Color32, fondos: &[(Color32, f32)]) -> Color32 {
    (0..=20)
        .map(|i| mix(color, text, i as f32 / 20.0))
        .find(|c| fondos.iter().all(|(f, min)| contrast(*c, *f) >= *min))
        .unwrap_or(text)
}

impl Palette {
    pub fn theme(&self) -> Theme {
        let (bg, sidebar, accent) = (rgb(self.bg), rgb(self.sidebar), rgb(self.accent));
        let text = match (self.id, self.light) {
            ("micromusic", _) => rgb(0xf6f1e6),
            (_, false) => mix(Color32::WHITE, accent, 0.05),
            (_, true) => mix(Color32::BLACK, accent, 0.14),
        };
        let hover = mix(bg, text, 0.07);
        let selected = mix(mix(bg, text, 0.06), accent, 0.14);
        let backs = [(bg, 4.5), (sidebar, 4.5), (hover, 4.5), (selected, 4.5)];
        // Sobre filas resaltadas el acento solo pinta iconos: con 3 basta y no pierde fuerza.
        let accent = legible(accent, text, &[(bg, 4.5), (sidebar, 4.5), (hover, 3.0), (selected, 3.0)]);
        let dark = mix(Color32::BLACK, bg, if self.light { 0.0 } else { 0.4 });
        Theme {
            light: self.light,
            bg,
            sidebar,
            window: if self.light { bg } else { mix(bg, text, 0.04) },
            field: mix(bg, text, 0.06),
            hover,
            selected,
            selection: mix(bg, accent, 0.35),
            banner: mix(bg, accent, 0.18),
            accent,
            on_accent: if contrast(Color32::WHITE, accent) > contrast(dark, accent) { Color32::WHITE } else { dark },
            playing: legible(rgb(self.playing), text, &backs),
            text,
            muted: legible(mix(bg, text, 0.62), text, &backs),
        }
    }
}

thread_local! {
    static CURRENT: Cell<Theme> = Cell::new(PALETTES[0].theme());
}

/// Tema activo (la interfaz se dibuja siempre desde el mismo hilo).
pub fn th() -> Theme {
    CURRENT.get()
}

pub fn set(theme: Theme) {
    CURRENT.set(theme);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todas_las_paletas_se_leen() {
        for p in &PALETTES {
            let t = p.theme();
            for (parte, back) in [("bg", t.bg), ("sidebar", t.sidebar), ("hover", t.hover), ("selected", t.selected), ("window", t.window), ("field", t.field), ("banner", t.banner)] {
                assert!(contrast(t.text, back) >= 7.0, "{}: texto sobre {parte} = {}", p.id, contrast(t.text, back));
                assert!(contrast(t.muted, back) >= 4.0, "{}: texto suave sobre {parte} = {}", p.id, contrast(t.muted, back));
            }
            for (back, icono) in [(t.bg, 4.5), (t.sidebar, 4.5), (t.hover, 3.0), (t.selected, 3.0)] {
                assert!(contrast(t.accent, back) >= icono && contrast(t.playing, back) >= 4.5, "{}", p.id);
            }
            assert!(contrast(t.on_accent, t.accent) >= 4.5, "{}: texto del botón", p.id);
            assert!(contrast(t.text, t.selection) >= 4.5, "{}: selección", p.id);
        }
    }

    #[test]
    fn ids_unicos_y_paleta_por_defecto() {
        for (i, p) in PALETTES.iter().enumerate() {
            assert!(PALETTES[..i].iter().all(|q| q.id != p.id));
            assert_eq!(find(p.id).name, p.name);
        }
        assert_eq!(find("no-existe").id, "micromusic");
    }
}
