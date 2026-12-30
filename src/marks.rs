//! El icono de cada servicio, para distinguir de dónde viene cada cosa cuando están los dos.
//!
//! Los dos piden no tocar sus iconos ni sus colores: el de Spotify va en un solo tono (el verde
//! solo vale sobre blanco o negro) y a 21 puntos como mínimo; el de YouTube Music, en su rojo.

use crate::config::Service;
use crate::fusion::owner;
use crate::themes::th;
use egui::epaint::QuadraticBezierShape;
use egui::{pos2, vec2, Color32, Painter, Pos2, Sense, Shape, Stroke, Ui, Vec2};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub const SIZE: f32 = 21.0;
const GAP: f32 = 5.0;
const RED: Color32 = Color32::from_rgb(0xff, 0, 0);

/// Con un solo servicio no hay nada que distinguir.
static ON: AtomicBool = AtomicBool::new(false);

pub fn show(on: bool) {
    ON.store(on, Relaxed);
}

/// Lo que ocupan los iconos de `uri`, con su separación. Nada si solo hay un servicio.
pub fn width(uri: &str, twin: Option<&str>) -> f32 {
    match (ON.load(Relaxed) && !uri.is_empty(), twin) {
        (false, _) => 0.0,
        (_, None) => SIZE + 8.0,
        _ => SIZE * 2.0 + GAP + 8.0,
    }
}

/// Dibuja el icono de `uri` (y el del otro servicio, si está en los dos) hacia la izquierda de
/// `right`. `ink` de 0 a 1.
pub fn paint(p: &Painter, right: Pos2, uri: &str, twin: Option<&str>, ink: f32) {
    if !ON.load(Relaxed) || uri.is_empty() {
        return;
    }
    let mut x = right.x - SIZE / 2.0;
    for u in twin.into_iter().chain([uri]) {
        service(p, pos2(x, right.y), owner(u), ink);
        x -= SIZE + GAP;
    }
}

/// El icono suelto, entre otros textos.
pub fn inline(ui: &mut Ui, of: Service) {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(SIZE), Sense::hover());
    service(ui.painter(), r.center(), of, 1.0);
    resp.on_hover_text(of.name());
}

/// Lo mismo, pero solo si hay dos servicios.
pub fn beside(ui: &mut Ui, uri: &str) {
    if ON.load(Relaxed) && !uri.is_empty() {
        inline(ui, owner(uri));
    }
}

pub fn service(p: &Painter, center: Pos2, of: Service, ink: f32) {
    // Dibujados sobre una cuadrícula de 24.
    let k = SIZE / 24.0;
    let at = |x: f32, y: f32| center + vec2(x - 12.0, y - 12.0) * k;
    match of {
        Service::Spotify => {
            p.circle_filled(center, SIZE / 2.0, th().text.gamma_multiply(ink));
            let hole = th().bg.gamma_multiply(ink);
            for (a, b, c, w) in [
                ((4.6, 8.4), (12.6, 5.9), (19.7, 9.9), 2.3),
                ((5.3, 12.3), (12.2, 10.3), (18.2, 13.7), 1.95),
                ((5.9, 15.9), (11.9, 14.3), (17.0, 17.1), 1.6),
            ] {
                let stroke = Stroke::new(w * k, hole);
                p.add(QuadraticBezierShape::from_points_stroke([at(a.0, a.1), at(b.0, b.1), at(c.0, c.1)], false, Color32::TRANSPARENT, stroke));
                for end in [a, c] {
                    p.circle_filled(at(end.0, end.1), w * k / 2.0, hole);
                }
            }
        }
        Service::Youtube => {
            let white = Color32::WHITE.gamma_multiply(ink);
            p.circle_filled(center, SIZE / 2.0, RED.gamma_multiply(ink));
            p.circle_stroke(center, 6.4 * k, Stroke::new(1.2 * k, white));
            p.add(Shape::convex_polygon(vec![at(9.8, 8.4), at(15.9, 12.0), at(9.8, 15.6)], white, Stroke::NONE));
        }
    }
}

/// Un botón con icono y nombre para elegir servicio. `true` al pulsarlo.
pub fn choice(ui: &mut Ui, of: Service, on: bool) -> bool {
    let font = egui::FontId::proportional(13.5);
    let words = ui.painter().layout_no_wrap(of.name().into(), font, if on { th().on_accent } else { th().text });
    let (r, resp) = ui.allocate_exact_size(vec2(words.size().x + SIZE + 28.0, 32.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, of.name()));
    let fill = if on { th().accent } else if resp.hovered() { th().selection } else { th().selected };
    ui.painter().rect_filled(r, 16.0, fill);
    // Sobre el acento, el icono necesita un fondo suyo para no perderse.
    let c = pos2(r.left() + 6.0 + SIZE / 2.0, r.center().y);
    if on {
        ui.painter().circle_filled(c, SIZE / 2.0 + 1.5, th().bg);
    }
    service(ui.painter(), c, of, 1.0);
    ui.painter().galley(pos2(c.x + SIZE / 2.0 + 8.0, r.center().y - words.size().y / 2.0), words, th().text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
