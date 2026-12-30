//! El disco que gira en la vista de lo que suena, con su vúmetro alrededor.

use crate::themes::th;
use egui::{pos2, vec2, Color32, Pos2, Stroke, TextureId, Ui, Vec2};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::time::Duration;

/// Hueco entre el disco y el vúmetro, y largo de sus rayas.
const GAP: f32 = 13.0;
const MARK: f32 = 13.0;
/// Lo que ocupa todo a partir del borde del disco.
pub const AROUND: f32 = GAP + MARK + 3.0;
/// Rayas por canal: el izquierdo sube por la izquierda y el derecho por la derecha.
const MARKS: usize = 46;
const SECONDS_PER_TURN: f32 = 14.0;
/// Hueco del centro, en proporción al radio.
const HOLE: f32 = 0.085;

#[derive(Clone, Copy, Default)]
pub struct Motion {
    at: f64,
    angle: f32,
    /// De 0 (parado) a 1.
    pub speed: f32,
    /// Cada golpe tal como suena: es lo que mueve la aurora.
    pub level: [f32; 2],
    /// Lo mismo, más tranquilo: es lo que enseña el vúmetro.
    shown: [f32; 2],
    /// Marca del último pico, que baja despacio.
    hold: [f32; 2],
    /// Lo más alto que ha sonado hace poco: el vúmetro se mide respecto a esto, para que se
    /// mueva igual con el volumen alto o bajo.
    loudest: f32,
}

impl Motion {
    fn advance(&mut self, now: f64, spinning: bool, peaks: [f32; 2]) {
        let dt = (now - self.at).clamp(0.0, 0.1) as f32;
        self.at = now;
        let goal = if spinning { 1.0 } else { 0.0 };
        self.speed += (goal - self.speed) * (dt * 2.5).min(1.0);
        if (goal - self.speed).abs() < 0.005 {
            self.speed = goal;
        }
        self.angle = (self.angle + self.speed * dt * TAU / SECONDS_PER_TURN) % TAU;
        self.loudest = (self.loudest * (1.0 - dt * 0.08)).max(peaks[0]).max(peaks[1]).max(0.01);
        for ch in 0..2 {
            let to = if spinning { height(peaks[ch] / self.loudest) } else { 0.0 };
            let up = to > self.level[ch];
            self.level[ch] += (to - self.level[ch]) * (dt * if up { 30.0 } else { 9.0 }).min(1.0);
            let to = if spinning { calm(peaks[ch] / self.loudest) } else { 0.0 };
            let up = to > self.shown[ch];
            self.shown[ch] += (to - self.shown[ch]) * (dt * if up { 10.0 } else { 4.0 }).min(1.0);
            self.hold[ch] = (self.hold[ch] - dt * 0.25).max(self.shown[ch]);
        }
    }

    fn still(&self) -> bool {
        self.speed == 0.0 && self.hold.iter().all(|h| *h < 0.004)
    }
}

/// De amplitud (0 a 1) a altura del vúmetro: en decibelios, como se oye.
fn height(x: f32) -> f32 {
    ((20.0 * x.max(1e-5).log10() + 26.0) / 26.0).clamp(0.0, 1.0).powf(1.3)
}

/// Altura en el vúmetro: abarca más decibelios, así un golpe lo mueve menos, y no llega al tope.
fn calm(x: f32) -> f32 {
    ((20.0 * x.max(1e-5).log10() + 40.0) / 40.0).clamp(0.0, 1.0) * 0.88
}

/// Avanza el giro y el vúmetro. `peaks` es el nivel, si suena en este PC.
pub fn advance(ui: &Ui, spinning: bool, peaks: Option<[f32; 2]>) -> Motion {
    let id = egui::Id::new("vinyl");
    let mut m = ui.data(|d| d.get_temp::<Motion>(id)).unwrap_or_default();
    m.advance(ui.input(|i| i.time), spinning, peaks.unwrap_or_default());
    ui.data_mut(|d| d.insert_temp(id, m));
    if !m.still() {
        // Unas 60 veces por segundo, sea cual sea la pantalla: egui resta un fotograma (16,7 ms)
        // a lo que se le pide, y con 16 ms dibujaría sin parar.
        ui.ctx().request_repaint_after(Duration::from_millis(32));
    }
    m
}

/// `cover` es la textura y su opacidad.
pub fn show(ui: &Ui, center: Pos2, radius: f32, cover: Option<(TextureId, f32)>, m: &Motion, metered: bool) {
    let hole = radius * HOLE;
    // Sombra suave por fuera.
    let shade = Color32::from_black_alpha(if th().light { 50 } else { 110 });
    ring(ui, center + vec2(0.0, 3.0), &[(radius - 2.0, shade), (radius + GAP - 2.0, Color32::TRANSPARENT)], None);
    // El disco: se ve mientras llega la portada, o si no hay.
    disc(ui, center, hole, radius, th().selected, None);
    match cover {
        Some((texture, alpha)) => disc(ui, center, hole, radius, Color32::WHITE.gamma_multiply(alpha), Some((texture, m.angle))),
        None => {
            for r in [0.35, 0.5, 0.65, 0.8, 0.93] {
                ui.painter().circle_stroke(center, radius * r, Stroke::new(1.0_f32, th().text.gamma_multiply(0.08)));
            }
        }
    }
    ui.painter().circle_stroke(center, hole + 0.5, Stroke::new(1.0_f32, Color32::from_black_alpha(70)));

    if metered {
        meter(ui, center, radius + GAP, m);
    }
}

fn meter(ui: &Ui, center: Pos2, r: f32, m: &Motion) {
    let off = th().text.gamma_multiply(0.10);
    for (ch, side) in [(0, 1.0), (1, -1.0)] {
        let held = (m.hold[ch] * MARKS as f32) as usize;
        for i in 0..MARKS {
            // De abajo (90°) hacia arriba por su lado.
            let a = FRAC_PI_2 + side * PI * (i as f32 + 0.5) / MARKS as f32;
            // La última raya se enciende poco a poco, así no va a saltos.
            let lit = (m.shown[ch] * MARKS as f32 - i as f32).clamp(0.0, 1.0);
            let on = if i as f32 > MARKS as f32 * 0.78 { th().playing } else { th().accent };
            let color = if held > 0 && i == held.min(MARKS - 1) { on } else { off.lerp_to_gamma(on, lit) };
            let dir = Vec2::angled(a);
            ui.painter().line_segment([center + dir * r, center + dir * (r + MARK)], Stroke::new(2.5_f32, color));
        }
    }
}

/// Corona con los bordes suavizados y, si se da, una imagen girada `angle`.
fn disc(ui: &Ui, center: Pos2, inner: f32, outer: f32, color: Color32, image: Option<(TextureId, f32)>) {
    let soft = 0.6;
    let clear = Color32::TRANSPARENT;
    let stops = [(inner - soft, clear), (inner + soft, color), (outer - soft, color), (outer + soft, clear)];
    ring(ui, center, &stops, image.map(|(t, a)| (t, a, outer)));
}

fn ring(ui: &Ui, center: Pos2, stops: &[(f32, Color32)], image: Option<(TextureId, f32, f32)>) {
    const N: u32 = 160;
    let mut mesh = egui::Mesh::with_texture(image.map_or_else(TextureId::default, |i| i.0));
    let rows = stops.len() as u32;
    for i in 0..=N {
        let a = i as f32 / N as f32 * TAU;
        for (r, color) in stops {
            let uv = match image {
                Some((_, turn, outer)) => pos2(0.5, 0.5) + Vec2::angled(a - turn) * (r / outer * 0.5).min(0.5),
                None => egui::epaint::WHITE_UV,
            };
            mesh.vertices.push(egui::epaint::Vertex { pos: center + Vec2::angled(a) * *r, uv, color: *color });
        }
    }
    for i in 0..N {
        for k in 0..rows - 1 {
            let (a, b) = (i * rows + k, (i + 1) * rows + k);
            mesh.add_triangle(a, a + 1, b);
            mesh.add_triangle(a + 1, b + 1, b);
        }
    }
    ui.painter().add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(m: &mut Motion, secs: f64, on: bool, peaks: [f32; 2]) {
        let end = m.at + secs;
        while m.at < end {
            m.advance(m.at + 0.016, on, peaks);
        }
    }

    #[test]
    fn spins_and_stops() {
        let mut m = Motion::default();
        play(&mut m, 4.0, true, [0.5, 0.25]);
        assert_eq!(m.speed, 1.0);
        assert!(m.level[0] > 0.95 && m.level[1] < m.level[0] && m.level[1] > 0.5);
        play(&mut m, 6.0, false, [0.5, 0.25]);
        assert!(m.still(), "parado no debe seguir gastando");
    }

    #[test]
    fn the_meter_moves_much_less_than_the_music() {
        let mut m = Motion::default();
        play(&mut m, 3.0, true, [0.8, 0.8]);
        let (mut music, mut meter) = ([1.0f32, 0.0f32], [1.0f32, 0.0f32]);
        // Dos golpes por segundo sobre un fondo 12 dB más bajo.
        for i in 0..250 {
            let p = if i % 31 < 6 { 0.8 } else { 0.2 };
            play(&mut m, 0.016, true, [p, p]);
            if i > 60 {
                music = [music[0].min(m.level[0]), music[1].max(m.level[0])];
                meter = [meter[0].min(m.shown[0]), meter[1].max(m.shown[0])];
            }
        }
        let (music, moved) = (music[1] - music[0], meter[1] - meter[0]);
        println!("música {music:.2}, vúmetro {moved:.2}");
        assert!(moved < music * 0.4 && moved > 0.05, "música {music}, vúmetro {moved}");
    }

    #[test]
    fn same_height_at_any_volume() {
        let (mut loud, mut soft) = (Motion::default(), Motion::default());
        play(&mut loud, 3.0, true, [0.8, 0.4]);
        play(&mut soft, 3.0, true, [0.08, 0.04]);
        assert!((loud.level[1] - soft.level[1]).abs() < 0.01);
    }
}
