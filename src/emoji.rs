//! Emojis en color. egui solo sabe dibujarlos de un color y parte en trozos los que se
//! componen de varios, así que al final de cada fotograma se cambian por su imagen.
//! Los dibujos son de Twemoji (CC BY 4.0); cada uno se baja la primera vez que aparece y se
//! guarda con las carátulas.

use egui::{pos2, vec2, Color32, Context, LayerId, Pos2, Rect, Shape, Vec2};
use std::sync::Arc;

const SOURCE: &str = "https://cdn.jsdelivr.net/gh/jdecked/twemoji@17.0.3/assets/72x72/";

/// Cambia los emojis de todo lo que se ha dibujado en este fotograma.
pub fn paint(ctx: &Context) {
    let mut layers: Vec<LayerId> = ctx.memory(|m| m.layer_ids().collect());
    if !layers.contains(&LayerId::background()) {
        layers.push(LayerId::background());
    }
    for id in layers {
        // Primero se buscan: pedir la imagen con los dibujos prestados bloquearía a egui.
        let found: Vec<(usize, Shape)> = ctx.graphics(|g| {
            let all = g.get(id).into_iter().flat_map(|l| l.all_entries().enumerate());
            all.filter(|(_, s)| wanted(&s.shape)).map(|(i, s)| (i, s.shape.clone())).collect()
        });
        if found.is_empty() {
            continue;
        }
        let mut found: std::collections::HashMap<usize, Shape> = found.into_iter().map(|(i, s)| (i, colored(ctx, s))).collect();
        ctx.graphics_mut(|g| {
            // Los índices solo se consiguen añadiendo: se rehace la lista en el mismo orden.
            let Some(list) = g.get_mut(id) else { return };
            let old = std::mem::take(list);
            for (i, s) in old.all_entries().enumerate() {
                list.add(s.clip_rect, found.remove(&i).unwrap_or_else(|| s.shape.clone()));
            }
        });
    }
}

fn wanted(s: &Shape) -> bool {
    match s {
        Shape::Text(t) => !t.galley.text().is_ascii() && t.galley.rows.iter().any(|r| (0..r.glyphs.len()).any(|i| sequence(r.glyphs[i..].iter().map(|g| g.chr)).is_some())),
        Shape::Vec(v) => v.iter().any(wanted),
        _ => false,
    }
}

fn colored(ctx: &Context, s: Shape) -> Shape {
    let mut t = match s {
        Shape::Text(t) => t,
        Shape::Vec(v) => return Shape::Vec(v.into_iter().map(|s| if wanted(&s) { colored(ctx, s) } else { s }).collect()),
        other => return other,
    };
    let mut images = Vec::new();
    let galley = Arc::make_mut(&mut t.galley);
    let sections = &galley.job.sections;
    for row in &mut galley.rows {
        let mut vertex = row.visuals.glyph_vertex_range.start;
        // Lo que se corre el resto del renglón: un emoji de tres piezas ocupa solo una.
        let mut shift = 0.0;
        let mut i = 0;
        while i < row.glyphs.len() {
            let found = sequence(row.glyphs[i..].iter().map(|g| g.chr)).and_then(|(n, name)| {
                let format = &sections[row.glyphs[i].section_index as usize].format;
                let side = format.font_id.size * 1.18;
                let url = format!("{SOURCE}{name}.png");
                let image = crate::covers::get(ctx, &url, side);
                // Si no existe o no hay internet, se queda el dibujo de siempre.
                (image.is_some() || !crate::covers::failed(ctx, &url, side)).then_some((n, side, image, format.color))
            });
            let n = found.as_ref().map_or(1, |f| f.0);
            let first = row.glyphs[i].pos;
            let width: f32 = row.glyphs[i..i + n].iter().map(|g| g.advance_width).sum();
            for g in &mut row.glyphs[i..i + n] {
                g.pos.x += shift;
                if !g.uv_rect.is_nothing() {
                    for v in &mut row.visuals.mesh.vertices[vertex..vertex + 4] {
                        v.pos = if found.is_some() { Pos2::ZERO } else { v.pos + vec2(shift, 0.0) };
                    }
                    vertex += 4;
                }
            }
            if let Some((_, side, image, color)) = found {
                let slot = side * 1.04;
                if let Some((texture, alpha)) = image {
                    let center = pos2(first.x + shift + slot / 2.0, first.y - side * 0.35);
                    let color = t.override_text_color.unwrap_or(if color == Color32::PLACEHOLDER { t.fallback_color } else { color });
                    let light = alpha * t.opacity_factor * color.a() as f32 / 255.0;
                    images.push((texture, Rect::from_center_size(center, Vec2::splat(side)), light));
                }
                shift += slot - width;
            }
            i += n;
        }
    }
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    let at = t.pos.to_vec2();
    let mut all = vec![Shape::Text(t)];
    all.extend(images.into_iter().map(|(tex, r, light)| Shape::image(tex, r.translate(at), uv, Color32::WHITE.gamma_multiply(light))));
    Shape::Vec(all)
}

/// Si aquí empieza un emoji, cuántos caracteres ocupa y cómo se llama su imagen.
fn sequence(chars: impl Iterator<Item = char>) -> Option<(usize, String)> {
    // Los más largos (familias, banderas de regiones) no pasan de aquí.
    let mut c = ['\0'; 16];
    let mut len = 0;
    for ch in chars.take(c.len()) {
        // Casi todo el texto se descarta con la primera letra.
        if len == 0 && !(ch >= '\u{A9}' || matches!(ch, '0'..='9' | '#' | '*')) {
            return None;
        }
        c[len] = ch;
        len += 1;
    }
    let is = |i: usize, w: char| i < len && c[i] == w;
    let regional = |i: usize| i < len && matches!(c[i], '\u{1F1E6}'..='\u{1F1FF}');
    let mut n;
    if regional(0) {
        if !regional(1) {
            return None;
        }
        n = 2;
    } else if matches!(c[0], '0'..='9' | '#' | '*') {
        n = if is(1, '\u{FE0F}') { 2 } else { 1 };
        if !is(n, '\u{20E3}') {
            return None;
        }
        n += 1;
    } else {
        if is(1, '\u{FE0E}') || !(colorful(c[0]) || is(1, '\u{FE0F}') && symbol(c[0])) {
            return None;
        }
        n = 1;
        loop {
            while n < len && matches!(c[n], '\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}') {
                n += 1;
            }
            if is(n, '\u{200D}') && n + 1 < len && (colorful(c[n + 1]) || symbol(c[n + 1])) {
                n += 2;
            } else {
                break;
            }
        }
    }
    // Twemoji solo pone el selector de color en los nombres de los compuestos.
    let joined = c[..n].contains(&'\u{200D}');
    let name = c[..n].iter().filter(|ch| joined || **ch != '\u{FE0F}').map(|ch| format!("{:x}", *ch as u32)).collect::<Vec<_>>().join("-");
    Some((n, name))
}

/// Los que son emoji sin más indicación.
fn colorful(c: char) -> bool {
    matches!(c as u32,
        0x231A..=0x231B | 0x23E9..=0x23EC | 0x23F0 | 0x23F3 | 0x25FD..=0x25FE | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267F | 0x2693
        | 0x26A1 | 0x26AA..=0x26AB | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA
        | 0x26FD | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF
        | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55 | 0x1F004 | 0x1F0CF | 0x1F18E | 0x1F191..=0x1F19A | 0x1F201 | 0x1F21A | 0x1F22F
        | 0x1F232..=0x1F236 | 0x1F238..=0x1F23A | 0x1F250..=0x1F251 | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F7E0..=0x1F7EB
        | 0x1F7F0 | 0x1F90C..=0x1F9FF | 0x1FA70..=0x1FAFF)
}

/// Símbolos que solo son emoji si lo piden, como ❤️ o ™️.
fn symbol(c: char) -> bool {
    matches!(c as u32, 0xA9 | 0xAE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2190..=0x2BFF | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x1F000..=0x1F2FF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_whole_emojis() {
        let of = |s: &str| sequence(s.chars());
        let name = |s: &str| of(s).map(|(n, name)| (n == s.chars().count(), name));
        for (s, file) in [
            ("🎵", "1f3b5"),
            ("😮‍💨", "1f62e-200d-1f4a8"),
            ("❤️", "2764"),
            ("❤️‍🔥", "2764-fe0f-200d-1f525"),
            ("👍🏽", "1f44d-1f3fd"),
            ("🇩🇴", "1f1e9-1f1f4"),
            ("1️⃣", "31-20e3"),
            ("👨‍👩‍👧‍👦", "1f468-200d-1f469-200d-1f467-200d-1f466"),
        ] {
            assert_eq!(name(s), Some((true, file.to_owned())), "{s}");
        }
        // Dos seguidos son dos, y el texto normal no se toca.
        assert_eq!(of("🔥🔥").unwrap().0, 1);
        for s in ["a", "1", "ñ", "™", "→", "★", "❤", "日", "", "🇩"] {
            assert_eq!(of(s), None, "{s}");
        }
    }
}
