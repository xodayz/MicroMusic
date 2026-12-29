//! Aurora boreal detrás del disco. Cada golpe de sonido nace en el centro y viaja hacia los
//! lados: el canal izquierdo por la izquierda y el derecho por la derecha.

use crate::themes::{mix, th};
use egui::ecolor::Hsva;
use crate::vinyl::Motion;
use egui::{pos2, Color32, Rect, Ui};
use std::time::Duration;

/// Lo que ha sonado hace poco, a 60 muestras por segundo: lo que tarda un golpe en llegar al borde.
const PAST: usize = 84;
const STEP: f32 = 1.0 / 60.0;
/// Luz con la música en pausa: se queda quieta y tenue.
const REST: f32 = 0.6;
/// Separación entre columnas, y desvanecido junto a los bordes.
const COLUMN: f32 = 6.0;
const EDGE: f32 = 110.0;

#[derive(Clone, Copy)]
struct Sky {
    at: f64,
    time: f32,
    light: f32,
    carry: f32,
    /// Media lenta de cada canal, para distinguir los golpes de lo que suena seguido.
    mean: [f32; 2],
    past: [[f32; 2]; PAST],
}

impl Default for Sky {
    fn default() -> Self {
        Self { at: 0.0, time: 0.0, light: REST, carry: 0.0, mean: [0.0; 2], past: [[0.0; 2]; PAST] }
    }
}

impl Sky {
    /// `speed` va de 0 (en pausa) a 1; `level`, lo alto que está el vúmetro.
    fn advance(&mut self, now: f64, speed: f32, level: [f32; 2]) {
        let dt = (now - self.at).clamp(0.0, 0.1) as f32;
        self.at = now;
        self.time += dt * speed;
        self.light += (REST + (1.0 - REST) * speed - self.light) * (dt * 2.0).min(1.0);
        let mut hit = [0.0; 2];
        for ch in 0..2 {
            self.mean[ch] += (level[ch] - self.mean[ch]) * (dt * 1.5).min(1.0);
            hit[ch] = (level[ch] * 0.4 + (level[ch] - self.mean[ch]).max(0.0) * 2.2).min(1.0);
        }
        self.carry += dt;
        while self.carry >= STEP {
            self.carry -= STEP;
            self.past.copy_within(0..PAST - 1, 1);
            self.past[0] = hit;
        }
    }

    /// Fuerza en `x`, de -1 (borde izquierdo) a 1 (derecho).
    fn power(&self, x: f32) -> f32 {
        let at = (x.abs() * (PAST - 2) as f32).min((PAST - 2) as f32);
        let (i, f) = (at as usize, at.fract());
        let of = |ch: usize| egui::lerp(self.past[i][ch]..=self.past[i + 1][ch], f);
        // En el centro se mezclan los dos canales, sin corte.
        egui::lerp(of(0)..=of(1), ((x + 0.15) / 0.3).clamp(0.0, 1.0))
    }

    fn still(&self) -> bool {
        (self.light - REST).abs() < 0.01 && self.past.iter().flatten().all(|p| *p < 0.01)
    }
}

/// Una cortina de luz.
struct Curtain {
    /// Altura de su borde inferior y lo que sube desde ahí, en proporción al hueco.
    base: f32,
    tall: f32,
    seed: f32,
    drift: f32,
    strength: f32,
}

const CURTAINS: [Curtain; 3] = [
    Curtain { base: 0.50, tall: 0.46, seed: 4.1, drift: -0.05, strength: 0.55 },
    Curtain { base: 0.63, tall: 0.50, seed: 0.0, drift: 0.07, strength: 0.80 },
    Curtain { base: 0.80, tall: 0.42, seed: 8.7, drift: 0.04, strength: 0.45 },
];

/// Alturas de cada columna (0 abajo, 1 arriba) y su luz: borde inferior nítido y subida suave.
const ROWS: [(f32, f32); 7] = [(-0.05, 0.0), (0.0, 0.80), (0.05, 1.0), (0.18, 0.66), (0.40, 0.34), (0.70, 0.12), (1.0, 0.0)];

pub fn show(ui: &Ui, area: Rect, motion: &Motion) {
    let id = egui::Id::new("aurora");
    let mut sky = ui.data(|d| d.get_temp::<Sky>(id)).unwrap_or_default();
    sky.advance(ui.input(|i| i.time), motion.speed, motion.level);
    ui.data_mut(|d| d.insert_temp(id, sky));
    if motion.speed > 0.0 || !sky.still() {
        ui.ctx().request_repaint_after(Duration::from_millis(32));
    }

    let t = th();
    let columns = (area.width() / COLUMN).ceil().max(2.0) as u32;
    let mut mesh = egui::Mesh::default();
    for (n, c) in CURTAINS.iter().enumerate() {
        let first = mesh.vertices.len() as u32;
        // Del color de acento a uno vecino hacia arriba, como en el cielo.
        let (low, high) = match n {
            0 => (turn(t.accent, 0.10), turn(t.accent, 0.20)),
            1 => (t.accent, turn(t.accent, 0.15)),
            _ => (turn(t.accent, -0.08), t.accent),
        };
        for i in 0..=columns {
            let f = i as f32 / columns as f32;
            let px = area.left() + f * area.width();
            // Las ondas se miden en píxeles: en una ventana ancha hay más, no más estiradas.
            let u = px / 420.0 + c.seed;
            let s = sky.time;
            let power = sky.power(f * 2.0 - 1.0);
            let wave = (u * 1.7 + s * (0.23 + c.drift)).sin() * 0.6 + (u * 3.9 - s * 0.31 + c.seed).sin() * 0.28 + (u * 8.3 + s * 0.47).sin() * 0.12;
            // Los rayos verticales: finos y a distinto ritmo que la onda.
            let rays = 0.74 + 0.16 * (u * 47.0 + wave * 9.0 + s * 0.9).sin() + 0.10 * (u * 83.0 - s * 1.3).sin();
            // Zonas del cielo sin luz, que se desplazan despacio.
            let patch = 0.72 + 0.28 * (u * 1.1 - s * (0.11 + c.drift) + c.seed * 2.0).sin();
            let side = smooth((px - area.left()).min(area.right() - px) / EDGE);
            let light = (c.strength * rays * patch * side * sky.light * (0.40 + 1.10 * power)).clamp(0.0, 1.0);
            let bottom = area.top() + area.height() * (c.base + wave * 0.10);
            let tall = area.height() * c.tall * (0.62 + 0.30 * power + 0.14 * wave.abs());
            for (up, bright) in ROWS {
                let y = bottom - up * tall;
                // Se apaga antes de llegar arriba: no hay corte con la barra de navegación.
                let top = smooth((y - area.top()) / 90.0);
                mesh.colored_vertex(pos2(px, y.max(area.top())), glow(mix(low, high, up.clamp(0.0, 1.0)), light * bright * top, t.light));
            }
        }
        let rows = ROWS.len() as u32;
        for i in 0..columns {
            for k in 0..rows - 1 {
                let (a, b) = (first + i * rows + k, first + (i + 1) * rows + k);
                mesh.add_triangle(a, a + 1, b);
                mesh.add_triangle(a + 1, b + 1, b);
            }
        }
    }
    ui.painter().with_clip_rect(area.intersect(ui.clip_rect())).add(mesh);
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// El mismo color con el tono girado (1 es la vuelta entera) y algo más vivo.
fn turn(color: Color32, by: f32) -> Color32 {
    let c = Hsva::from(color);
    Hsva::new((c.h + by).rem_euclid(1.0), (c.s * 1.1).min(1.0), c.v.max(0.75), 1.0).into()
}

/// En oscuro la luz se suma al fondo; en claro, donde sumar no se vería, lo tiñe.
fn glow(color: Color32, light: f32, on_light: bool) -> Color32 {
    let c = color.gamma_multiply(light * if on_light { 0.45 } else { 0.72 });
    if on_light {
        c
    } else {
        Color32::from_rgba_premultiplied(c.r(), c.g(), c.b(), c.a() / 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(sky: &mut Sky, secs: f64, speed: f32, level: [f32; 2]) {
        let end = sky.at + secs;
        while sky.at < end {
            sky.advance(sky.at + 0.016, speed, level);
        }
    }

    #[test]
    fn hits_travel_outwards_by_channel() {
        let mut sky = Sky::default();
        run(&mut sky, 3.0, 1.0, [0.0; 2]);
        run(&mut sky, 0.1, 1.0, [1.0, 0.0]);
        assert!(sky.power(-0.2) < 0.01, "el golpe aún no ha llegado al lado");
        run(&mut sky, 0.6, 1.0, [0.0; 2]);
        assert!(sky.power(-0.45) > 0.3 && sky.power(0.45) < 0.01);
        assert!(sky.power(-1.0) < 0.01);
    }

    #[test]
    fn rests_when_paused() {
        let mut sky = Sky::default();
        run(&mut sky, 2.0, 1.0, [0.8, 0.8]);
        assert!(!sky.still());
        run(&mut sky, 5.0, 0.0, [0.0; 2]);
        assert!(sky.still(), "en pausa no debe seguir gastando");
        assert!(sky.light > 0.3);
    }
}
