//! Tu perfil y tus estadísticas de escucha.

use crate::api::{self, User};
use crate::app::{Content, Dialog, LibFilter, LibItem, MicroMusicApp, View};
use crate::settings::name_of;
use crate::skeleton;
use crate::stats::{self, Bar, Span};
use crate::themes::th;
use crate::views::{
    artist_card, bold, card, chip, cover, ic, icon_at, icon_button, muted, nav, popup, primary_button, reveal, section, shelf, track_row, Action, Actions, Card, ListSrc, RowOpts,
};
use egui::{pos2, vec2, Align, Align2, FontId, Layout, Pos2, Rect, ScrollArea, Sense, Stroke, Ui, Vec2};

/// Tu foto en un círculo, o tu inicial si no tienes.
pub(crate) fn avatar(ui: &Ui, center: Pos2, size: f32, u: &User) {
    let r = Rect::from_center_size(center, Vec2::splat(size));
    if let Some(url) = api::pick_image(&u.images, size as u32) {
        return cover(ui, r, Some(&url), size / 2.0, ic::PERSON);
    }
    ui.painter().circle_filled(center, size / 2.0, th().accent);
    let first = name_of(u).chars().next().unwrap_or(' ').to_uppercase().to_string();
    let font = FontId::new((size * 0.5).round(), egui::FontFamily::Name("bold".into()));
    ui.painter().text(center, Align2::CENTER_CENTER, first, font, th().on_accent);
}

pub(crate) fn view(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let Some(user) = &app.user else {
        return skeleton::view(app, ui);
    };
    let of = |keep: fn(&LibItem) -> bool| app.library.iter().filter(move |i| keep(i)).collect::<Vec<_>>();
    let public = of(|i| i.own == Some(true));
    let private = of(|i| i.own == Some(false));
    let followed = of(|i| i.filter == LibFilter::Artists);
    ScrollArea::vertical().id_salt("profile").auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(160.0), Sense::hover());
            avatar(ui, r.center(), 160.0, user);
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.add_space(28.0);
                ui.add(egui::Label::new(bold(name_of(user), 34.0)).truncate());
                // Mientras llega la biblioteca, el hueco ya está reservado.
                let line = if app.library_loaded {
                    let count = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
                    format!("{} · {}", count(public.len() + private.len(), "playlist", "playlists"), count(followed.len(), "artista seguido", "artistas seguidos"))
                } else {
                    " ".into()
                };
                ui.label(muted(line));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let stats = egui::Button::new("Estadísticas").corner_radius(17).min_size(vec2(0.0, 34.0));
                    if ui.add(stats).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        actions.push(Action::Nav(View::Stats));
                    }
                    if !app.youtube() && icon_button(ui, ic::EDIT, 15.0, th().muted, "Editar tu perfil en Spotify").clicked() {
                        actions.push(Action::Open(format!("https://open.spotify.com/user/{}", user.id)));
                    }
                });
            });
        });

        section(ui, if app.youtube() { "Lo que has escuchado hace poco" } else { "Lo que más escuchas" });
        // YouTube Music solo da el historial, sin periodos.
        if !app.youtube() {
            ui.horizontal(|ui| {
            for (label, r) in [("Último mes", "short_term"), ("6 meses", "medium_term"), ("Un año", "long_term")] {
                if chip(ui, label, app.top_range == r).clicked() && app.top_range != r {
                    actions.push(Action::TopRange(r));
                }
            }
            });
            ui.add_space(6.0);
        }
        most_played(app, ui, actions);

        if app.youtube() {
            // Su biblioteca no dice cuáles son públicas.
            items(ui, "Tus playlists", &private, actions);
        } else {
            items(ui, "Playlists públicas", &public, actions);
            items(ui, "Playlists privadas", &private, actions);
        }
        items(ui, "Artistas que sigues", &followed, actions);
        ui.add_space(20.0);
    });
}

fn most_played(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let start = ui.cursor().min;
    let ready = !app.loading;
    match &app.content {
        Content::Failed(e) if ready => {
            ui.horizontal(|ui| {
                ui.label(muted(e));
                if ui.button("Recargar").clicked() {
                    actions.push(Action::Reload);
                }
            });
        }
        Content::Profile { top_tracks, top_artists } if ready => {
            if top_tracks.is_empty() && top_artists.is_empty() {
                ui.label(muted("Aún no has escuchado lo suficiente."));
            }
            if !top_artists.is_empty() {
                shelf(ui, "profile-artists", |ui| top_artists.iter().take(20).for_each(|a| artist_card(ui, a, actions)));
            }
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let o = RowOpts { src: ListSrc::ProfileTop, show_cover: true, show_album: true, editable: false, reorder: false };
                for (i, t) in top_tracks.iter().take(5).enumerate() {
                    track_row(app, ui, i, t, o, actions);
                }
            });
            if top_tracks.len() > 5 && ui.link(if app.youtube() { "Ver el historial" } else { "Ver todas las canciones" }).clicked() {
                actions.push(Action::Nav(View::Top));
            }
        }
        _ => {
            skeleton::cards(ui, true, true);
            ui.add_space(skeleton::SHELF_BAR);
            skeleton::rows(ui, Some(5), true, true);
        }
    }
    let area = Rect::from_min_max(start, pos2(ui.max_rect().right(), ui.cursor().top().max(start.y)));
    reveal(ui, "profile", area, ready, th().bg);
}


fn items(ui: &mut Ui, title: &str, list: &[&LibItem], actions: &mut Actions) {
    if list.is_empty() {
        return;
    }
    section(ui, title);
    shelf(ui, title, |ui| {
        for it in list {
            let round = it.filter == LibFilter::Artists;
            let c = Card {
                title: &it.title,
                // El título de la sección ya dice qué son.
                subtitle: if round { "" } else { it.subtitle.trim_start_matches("Playlist · ") },
                image: it.image.clone(),
                round,
                icon: crate::nav::lib_icon(it.filter),
                play: Some(Action::PlayContext(it.uri.clone(), false)),
                open: nav(&it.uri),
                uri: &it.uri,
                twin: None,
            };
            card(ui, c, actions);
        }
    });
}

// ───────────────────────────── Estadísticas ─────────────────────────────

pub(crate) fn stats_view(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let empty = app.listened().is_empty();
    ui.horizontal(|ui| {
        ui.label(bold("Estadísticas", 28.0));
        if app.counting() || !empty {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                let resp = icon_at(ui, r, ic::MORE, 16.0, th().muted, "Opciones");
                let id = ui.id().with("stats-menu");
                if resp.clicked() {
                    ui.memory_mut(|m| m.toggle_popup(id));
                }
                popup(ui, id, &resp, resp.rect.center().x, false, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                    ui.set_min_width(150.0);
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
                    ui.with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
                        if ui.button(if app.counting() { "Dejar de contar" } else { "Volver a contar" }).clicked() {
                            actions.push(Action::CountStats(!app.counting()));
                        }
                        if !empty && ui.button("Borrar todo…").clicked() {
                            actions.push(Action::Dialog(Dialog::ClearStats));
                        }
                    });
                });
            });
        }
    });
    if !app.counting() && empty {
        return ask(ui, !app.youtube(), actions);
    }
    if empty {
        ui.label(muted("Aún no hay nada. Se cuenta la música que suena con MicroMusic abierto."));
        return;
    }
    let (today, _) = stats::local_now();
    let span = app.stats_span;
    let stats = app.listened();
    ScrollArea::vertical().id_salt("stats").auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (label, s) in [("7 días", Span::Week), ("30 días", Span::Month), ("12 meses", Span::Year)] {
                if chip(ui, label, span == s).clicked() {
                    app.stats_span = s;
                }
            }
            if !app.counting() {
                ui.label(muted("En pausa"));
            }
        });
        let bars = stats.bars(span, today);
        let hours = stats.hours(span, today);
        ui.add_space(14.0);
        facts(ui, &bars, &hours, stats.streak(today));

        section(ui, if span == Span::Year { "Por mes" } else { "Por día" });
        let values: Vec<u32> = bars.iter().map(|b| b.secs).collect();
        let name = |i: usize| match span {
            Span::Year => stats::month_name(bars[i].day).to_owned(),
            _ => format!("{} {}", stats::weekday(bars[i].day), stats::short_date(bars[i].day)),
        };
        let axis = |i: usize| match span {
            Span::Week => Some(stats::weekday(bars[i].day).to_owned()),
            // De cinco en cinco, contando desde hoy.
            Span::Month => ((bars.len() - 1 - i) % 5 == 0).then(|| stats::short_date(bars[i].day)),
            Span::Year => Some(stats::month_name(bars[i].day).to_owned()),
        };
        chart(ui, "days", &values, name, axis);

        section(ui, "Por hora");
        chart(ui, "hours", &hours, |h| format!("De {h}:00 a {}:00", (h + 1) % 24), |h| (h % 3 == 0).then(|| format!("{h}:00")));
        ui.add_space(20.0);
    });
}

/// Antes de contar nada: qué se guarda y qué dice Spotify.
fn ask(ui: &mut Ui, spotify: bool, actions: &mut Actions) {
    ui.add_space(6.0);
    ui.scope(|ui| {
        ui.set_max_width(560.0);
        ui.label("Cuenta los minutos que escuchas por día y hora. No apunta qué canciones son y no sale de este PC. Se borra al cerrar sesión.");
        if spotify {
            ui.add_space(6.0);
            ui.label("Las normas de Spotify para desarrolladores no permiten llevar estadísticas de uso, y no hacen excepción con las personales. Si lo activas, es decisión tuya.");
        }
    });
    ui.add_space(12.0);
    if primary_button(ui, "Activar").clicked() {
        actions.push(Action::CountStats(true));
    }
}

/// El total del periodo en grande y, al lado, la racha y la hora favorita.
fn facts(ui: &mut Ui, bars: &[Bar], hours: &[u32; 24], streak: u32) {
    let total: u32 = bars.iter().map(|b| b.secs).sum();
    let best = (0..24).max_by_key(|h| (hours[*h], 24 - h)).filter(|h| hours[*h] > 0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 44.0;
        let fact = |ui: &mut Ui, name: &str, value: String| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(muted(name).size(13.0));
                ui.label(bold(value, 26.0));
            });
        };
        fact(ui, "Has escuchado", stats::duration(total));
        fact(ui, "Racha", if streak == 1 { "1 día".into() } else { format!("{streak} días") });
        if let Some(h) = best {
            fact(ui, "Hora favorita", format!("{h}:00"));
        }
    });
}

/// Un tope redondo para el eje: el primero que cubre `max`.
fn ceiling(max: u32) -> u32 {
    const MIN: [u32; 13] = [5, 10, 15, 30, 60, 120, 180, 240, 360, 480, 720, 960, 1440];
    MIN.iter().map(|m| m * 60).find(|m| *m >= max).unwrap_or_else(|| max.div_ceil(36_000) * 36_000)
}

/// Columnas de una sola serie. Al pasar por encima se dice el valor exacto.
fn chart(ui: &mut Ui, id: &str, values: &[u32], name: impl Fn(usize) -> String, axis: impl Fn(usize) -> Option<String>) {
    const LEFT: f32 = 58.0;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width().min(900.0), 176.0), Sense::hover());
    if !ui.is_rect_visible(area) {
        return;
    }
    let plot = Rect::from_min_max(area.min + vec2(LEFT, 10.0), area.max - vec2(4.0, 24.0));
    let top = ceiling(values.iter().copied().max().unwrap_or(0));
    let font = FontId::proportional(11.5);
    for (at, strong) in [(top, false), (top / 2, false), (0, true)] {
        let y = egui::remap(at as f32, 0.0..=top as f32, plot.bottom()..=plot.top());
        ui.painter().hline(plot.x_range(), y, Stroke::new(1.0_f32, th().text.gamma_multiply(if strong { 0.25 } else { 0.08 })));
        // Las medias horas de un tope impar darían rótulos raros: solo tope y cero.
        if at == top || at == 0 {
            let label = if at == 0 { "0".into() } else { stats::duration(at) };
            ui.painter().text(pos2(plot.left() - 10.0, y), Align2::RIGHT_CENTER, label, font.clone(), th().muted);
        }
    }
    let step = plot.width() / values.len() as f32;
    let w = (step - 2.0).min(28.0);
    for (i, v) in values.iter().enumerate() {
        let x = plot.left() + (i as f32 + 0.5) * step;
        // Responde toda la columna, no solo lo pintado.
        let column = Rect::from_x_y_ranges(x - step / 2.0..=x + step / 2.0, plot.top()..=area.bottom());
        let resp = ui.interact(column, ui.id().with((id, i)), Sense::hover());
        let says = format!("{}: {}", name(i), stats::duration(*v));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &says));
        let hot = resp.hovered();
        if hot {
            ui.painter().rect_filled(column.with_max_y(plot.bottom()), 0.0, th().text.gamma_multiply(0.05));
        }
        if *v > 0 {
            let h = (*v as f32 / top as f32 * plot.height()).max(2.0);
            let bar = Rect::from_x_y_ranges(x - w / 2.0..=x + w / 2.0, plot.bottom() - h..=plot.bottom());
            let r = 4.0_f32.min(h).min(w / 2.0) as u8;
            ui.painter().rect_filled(bar, egui::CornerRadius { nw: r, ne: r, sw: 0, se: 0 }, th().accent);
        }
        if let Some(l) = axis(i) {
            ui.painter().text(pos2(x, area.bottom()), Align2::CENTER_BOTTOM, l, font.clone(), if hot { th().text } else { th().muted });
        }
        resp.on_hover_text_at_pointer(says);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_has_round_tops() {
        assert_eq!([0, 200, 3_601, 86_401].map(ceiling), [300, 300, 7_200, 108_000]);
    }
}
