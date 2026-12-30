//! Siluetas ("skeletons") con la forma de lo que se está cargando, y la pantalla de error.
//!
//! Usan las mismas medidas que las vistas reales para que nada salte al llegar los datos.

use crate::app::{MicroMusicApp, SearchTab, View};
use crate::themes::th;
use crate::views::{best_height, bold, columns, icon_font, muted, primary_button, section, tile_grid, CARD, CARD_GAP, CARD_H, ROW_H};
use egui::{lerp, pos2, vec2, Rect, RichText, ScrollArea, Sense, Ui, Vec2};
use std::time::Duration;

/// Lo que ocupa bajo las tarjetas la barra de desplazamiento lateral de `shelf`.
pub const SHELF_BAR: f32 = 20.0;

/// Bloque gris que "respira" mientras llegan los datos.
fn block(ui: &Ui, rect: Rect, radius: f32) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let t = ui.input(|i| i.time);
    let wave = ((t * 3.0 - rect.center().x as f64 * 0.004).sin() * 0.5 + 0.5) as f32;
    let base = ui.visuals().panel_fill.lerp_to_gamma(th().text, lerp(0.07..=0.15, wave));
    ui.painter().rect_filled(rect, radius, base);
    // 20 imágenes por segundo bastan, y solo mientras haya algo cargando.
    ui.ctx().request_repaint_after(Duration::from_millis(50));
}

/// Línea de texto falsa: ocupa `h` de alto y pinta una barra más fina en el centro.
fn line(ui: &mut Ui, w: f32, h: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(w.min(ui.available_width()), h), Sense::hover());
    block(ui, Rect::from_center_size(r.center(), vec2(r.width(), h * 0.6)), 4.0);
}

/// Anchos distintos para que las filas no parezcan una tabla.
fn vary(i: usize) -> f32 {
    [0.62, 0.45, 0.74, 0.53, 0.38, 0.67][i % 6]
}

/// Misma forma que `track_row`.
fn row(ui: &mut Ui, i: usize, cover: bool, album: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
    let album = album && rect.width() >= crate::views::ALBUM_MIN;
    let (x, w, album_x) = columns(rect, cover, album);
    let y = rect.center().y;
    block(ui, Rect::from_center_size(pos2(rect.left() + 24.0, y), vec2(12.0, 10.0)), 3.0);
    if cover {
        block(ui, Rect::from_center_size(pos2(rect.left() + 68.0, y), Vec2::splat(40.0)), 4.0);
    }
    let w = w.clamp(40.0, 420.0);
    block(ui, Rect::from_min_size(pos2(x, y - 15.0), vec2(w * vary(i), 12.0)), 4.0);
    block(ui, Rect::from_min_size(pos2(x, y + 5.0), vec2(w * vary(i + 2) * 0.6, 9.0)), 4.0);
    if album {
        block(ui, Rect::from_min_size(pos2(album_x, y - 5.0), vec2(rect.width() * 0.26 * vary(i + 1), 10.0)), 4.0);
    }
    block(ui, Rect::from_min_size(pos2(rect.right() - 78.0, y - 5.0), vec2(30.0, 10.0)), 4.0);
}

/// `n` filas de canciones, o las que quepan en pantalla.
pub fn rows(ui: &mut Ui, n: Option<usize>, cover: bool, album: bool) {
    let n = n.unwrap_or((ui.clip_rect().bottom() - ui.cursor().top()).max(ROW_H) as usize / ROW_H as usize + 1);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        (0..n).for_each(|i| row(ui, i, cover, album));
    });
}

/// Misma forma que `card`.
fn card(ui: &mut Ui, i: usize, round: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(CARD, CARD_H), Sense::hover());
    let img = Rect::from_min_size(rect.min, Vec2::splat(CARD));
    block(ui, img, if round { CARD / 2.0 } else { 6.0 });
    block(ui, Rect::from_min_size(pos2(img.left(), img.bottom() + 11.0), vec2(CARD * (vary(i) + 0.2), 12.0)), 4.0);
    // Las de artista solo llevan el nombre.
    if !round {
        block(ui, Rect::from_min_size(pos2(img.left(), img.bottom() + 31.0), vec2(CARD * vary(i + 1), 9.0)), 4.0);
    }
}

/// Tarjetas: una fila, o las que llenen la pantalla.
pub fn cards(ui: &mut Ui, one_row: bool, round: bool) {
    let cols = (((ui.available_width() + CARD_GAP.x) / (CARD + CARD_GAP.x)) as usize).max(1);
    let left = (ui.clip_rect().bottom() - ui.cursor().top()).max(1.0);
    let lines = if one_row { 1 } else { (left / (CARD_H + CARD_GAP.y)).ceil() as usize };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = CARD_GAP;
        for l in 0..lines {
            ui.horizontal(|ui| (0..cols).for_each(|c| card(ui, l * cols + c, round)));
        }
    });
}

/// Filas de la barra lateral (misma forma que `library_row`).
pub fn sidebar(ui: &mut Ui) {
    // Se pinta sin reservar sitio: la última fila puede quedar cortada por abajo.
    let area = ui.available_rect_before_wrap();
    for i in 0..(area.height() / 52.0).ceil() as usize {
        let r = Rect::from_min_size(area.min + vec2(0.0, i as f32 * 52.0), vec2(area.width(), 52.0));
        let small = r.width() < 100.0;
        block(ui, Rect::from_center_size(pos2(if small { r.center().x } else { r.left() + 26.0 }, r.center().y), Vec2::splat(40.0)), 4.0);
        if small {
            continue;
        }
        let w = r.width() - 66.0;
        block(ui, Rect::from_min_size(pos2(r.left() + 56.0, r.top() + 11.0), vec2(w * (vary(i) + 0.2), 11.0)), 4.0);
        block(ui, Rect::from_min_size(pos2(r.left() + 56.0, r.top() + 31.0), vec2(w * vary(i + 1), 9.0)), 4.0);
    }
}

fn fixed(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical().id_salt("skeleton").auto_shrink([false, false]).enable_scrolling(false).show(ui, add);
}

/// Cabecera y lista de una playlist, álbum, podcast… `title` si ya se conoce.
fn list(ui: &mut Ui, title: Option<&str>, cover: bool, album: bool) {
    if let Some(t) = title {
        ui.label(bold(t, 30.0));
        line(ui, 130.0, 14.0);
        ui.add_space(6.0);
        line(ui, 110.0, 34.0);
    } else {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(160.0), Sense::hover());
            block(ui, r, 8.0);
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.add_space(14.0);
                line(ui, 320.0, 38.0);
                line(ui, 210.0, 14.0);
                ui.add_space(6.0);
                line(ui, 170.0, 40.0);
            });
        });
    }
    ui.add_space(8.0);
    // En una ventana estrecha el buscador baja a su propia línea (ver `tracks_header`).
    if ui.available_width() < 600.0 && matches!(title, None | Some("Lo que más escuchas" | "Historial")) {
        ui.add_space(32.0);
    }
    list_body(ui, cover, album);
}

/// Lo que va debajo de la cabecera de una lista: títulos de columna y filas.
pub fn list_body(ui: &mut Ui, cover: bool, album: bool) {
    ui.add_space(32.0);
    rows(ui, None, cover, album);
}

/// Accesos rápidos de Inicio.
pub fn tiles(ui: &mut Ui) {
    let (cols, w) = tile_grid(ui);
    for _ in 0..2 {
        ui.horizontal(|ui| {
            for _ in 0..cols {
                let (r, _) = ui.allocate_exact_size(vec2(w, 58.0), Sense::hover());
                block(ui, r, 6.0);
            }
        });
    }
}

/// Silueta de la pantalla que se está abriendo.
pub fn view(app: &MicroMusicApp, ui: &mut Ui) {
    fixed(ui, |ui| match &app.view {
        View::Home => {
            tiles(ui);
            section(ui, "Escuchado hace poco");
            cards(ui, true, false);
            ui.add_space(SHELF_BAR);
            section(ui, "Tus artistas del último mes");
            cards(ui, true, true);
        }
        View::Profile => {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(160.0), Sense::hover());
                block(ui, r, 80.0);
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.add_space(28.0);
                    line(ui, 280.0, 42.0);
                    line(ui, 210.0, 16.0);
                });
            });
            section(ui, if app.youtube() { "Lo que has escuchado hace poco" } else { "Lo que más escuchas" });
            ui.add_space(40.0);
            cards(ui, true, true);
            ui.add_space(SHELF_BAR);
            rows(ui, Some(5), true, true);
        }
        View::Artist(_) => {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(160.0), Sense::hover());
                block(ui, r, 80.0);
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.add_space(36.0);
                    line(ui, 280.0, 42.0);
                    line(ui, 190.0, 40.0);
                });
            });
            section(ui, "Destacadas");
            rows(ui, Some(5), true, true);
            section(ui, "Álbumes");
            cards(ui, true, false);
        }
        View::Liked => list(ui, Some("Canciones que te gustan"), true, true),
        View::Top => list(ui, Some(if app.youtube() { "Historial" } else { "Lo que más escuchas" }), true, true),
        View::Episodes => list(ui, Some("Tus episodios"), true, false),
        View::Album(_) => list(ui, None, false, false),
        View::Show(_) => list(ui, None, true, false),
        _ => list(ui, None, true, true),
    });
}

/// Silueta del DJ: dos bloques con su título.
pub fn dj(ui: &mut Ui) {
    line(ui, 120.0, 34.0);
    for _ in 0..2 {
        ui.add_space(16.0);
        line(ui, 240.0, 26.0);
        rows(ui, Some(5), true, true);
    }
}

/// Silueta de los resultados, según la pestaña de búsqueda.
pub fn search(ui: &mut Ui, tab: SearchTab) {
    fixed(ui, |ui| match tab {
        SearchTab::All => {
            crate::views::best_layout(
                ui,
                |ui| {
                    section(ui, "Resultado principal");
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), best_height(ui)), Sense::hover());
                    block(ui, r, 10.0);
                },
                |ui| {
                    section(ui, "Canciones");
                    rows(ui, Some(4), true, true);
                },
            );
            section(ui, "Artistas");
            cards(ui, true, true);
            ui.add_space(SHELF_BAR);
            section(ui, "Álbumes");
            cards(ui, true, false);
        }
        SearchTab::Tracks => {
            ui.add_space(8.0);
            rows(ui, None, true, true);
        }
        SearchTab::Episodes => {
            ui.add_space(8.0);
            rows(ui, None, true, false);
        }
        SearchTab::Artists | SearchTab::Albums | SearchTab::Playlists | SearchTab::Shows => {
            ui.add_space(8.0);
            cards(ui, false, tab == SearchTab::Artists);
        }
    });
}

/// Pantalla de error en el centro del espacio libre. Devuelve `true` al pulsar "Recargar".
pub fn error(ui: &mut Ui, message: &str) -> bool {
    // El alto real del bloque se conoce tras dibujarlo una vez.
    let id = ui.id().with("error-alto");
    let h = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(170.0);
    ui.add_space(((ui.available_height() - h) / 2.0).max(8.0));
    let mut clicked = false;
    let r = ui.vertical_centered(|ui| {
        ui.set_max_width(ui.available_width().min(460.0));
        ui.label(RichText::new('\u{E783}').font(icon_font(42.0)).color(th().muted));
        ui.add_space(8.0);
        ui.label(bold("No se pudo cargar", 22.0));
        ui.label(muted(message));
        ui.add_space(14.0);
        clicked = primary_button(ui, "Recargar").clicked();
    });
    ui.data_mut(|d| d.insert_temp(id, r.response.rect.height()));
    clicked
}
