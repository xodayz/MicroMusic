//! Pantalla de ajustes: apartados a la izquierda y, a la derecha, grupos de filas con el
//! nombre a un lado y su control al otro. Los cambios se aplican al momento.

use crate::api::User;
use crate::app::{Dialog, MicroMusicApp};
use crate::audio::{Gains, Status, BANDS, RANGE};
use crate::config::{EqPreset, Service, MAX_PRESETS};
use crate::marks;
use crate::themes::{self, th};
use crate::views::{bold, chip, ic, icon_at, muted, primary_button, switch_row, text, Action, Actions};
use egui::{pos2, vec2, Align, Align2, CursorIcon, FontId, Layout, Rect, ScrollArea, Sense, Stroke, Ui, UiBuilder, Vec2};

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Tab {
    #[default]
    General,
    Look,
    Sound,
    Player,
    Connection,
    Keys,
}

const TABS: [(Tab, char, &str); 6] = [
    (Tab::General, ic::PERSON, "General"),
    (Tab::Look, ic::COLOR, "Apariencia"),
    (Tab::Sound, ic::EQUALIZER, "Ecualizador"),
    (Tab::Player, ic::SPEAKER, "Reproductor"),
    (Tab::Connection, ic::LINK, "Conexión"),
    (Tab::Keys, ic::KEYBOARD, "Atajos"),
];

/// Ancho cómodo de leer: el control no queda lejos de su nombre.
const WIDTH: f32 = 600.0;
const ROW: f32 = 52.0;

/// Con YouTube Music no hay códigos que configurar.
fn tabs(app: &MicroMusicApp) -> impl Iterator<Item = (Tab, char, &'static str)> {
    let youtube = app.youtube();
    TABS.into_iter().filter(move |t| !youtube || t.0 != Tab::Connection)
}

pub fn view(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let area = ui.available_rect_before_wrap();
    let wide = area.width() >= 640.0;
    let body = if wide {
        let menu = Rect::from_min_size(area.min, vec2(176.0, area.height()));
        ui.allocate_new_ui(UiBuilder::new().max_rect(menu), |ui| {
            ui.label(bold("Ajustes", 28.0));
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            for (tab, icon, label) in tabs(app) {
                if crate::nav::item(ui, icon, label, app.tab == tab).clicked() {
                    app.tab = tab;
                }
            }
        });
        Rect::from_min_max(pos2(menu.right() + 32.0, area.top()), area.max)
    } else {
        ui.label(bold("Ajustes", 28.0));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (tab, _, label) in tabs(app) {
                if chip(ui, label, app.tab == tab).clicked() {
                    app.tab = tab;
                }
            }
        });
        ui.add_space(8.0);
        ui.available_rect_before_wrap()
    };
    ui.allocate_new_ui(UiBuilder::new().max_rect(body), |ui| {
        ScrollArea::vertical().id_salt(app.tab as u8).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width((ui.available_width() - 12.0).min(WIDTH));
            if wide {
                ui.add_space(7.0);
                ui.label(bold(TABS.iter().find(|t| t.0 == app.tab).map_or("", |t| t.2), 20.0));
                ui.add_space(10.0);
            }
            match app.tab {
                Tab::General => general(app, ui, actions),
                Tab::Look => look(app, ui),
                Tab::Sound => equalizer(app, ui),
                Tab::Player => player(app, ui, actions),
                Tab::Connection => connection(app, ui, actions),
                Tab::Keys => keys(ui),
            }
            ui.add_space(24.0);
        });
    });
}

// ── Piezas ──

/// Filas relacionadas, juntas en un mismo bloque.
fn group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    if !title.is_empty() {
        ui.label(bold(title, 14.5));
    }
    egui::Frame::default().fill(th().field).corner_radius(10).inner_margin(egui::Margin::symmetric(16, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        // Sobre el bloque, los controles necesitan otro fondo para distinguirse.
        let v = ui.visuals_mut();
        v.widgets.inactive.weak_bg_fill = th().selected;
        v.widgets.open.weak_bg_fill = th().selected;
        v.widgets.hovered.weak_bg_fill = th().selection;
        v.widgets.active.weak_bg_fill = th().selection;
        v.extreme_bg_color = th().bg;
        add(ui);
    });
    ui.add_space(16.0);
}

fn divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, th().text.gamma_multiply(0.08));
}

/// Una fila: nombre (y aclaración) a la izquierda, `control` a la derecha.
fn row(ui: &mut Ui, title: &str, detail: &str, control: impl FnOnce(&mut Ui)) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let mut right = ui.new_child(UiBuilder::new().max_rect(r).layout(Layout::right_to_left(Align::Center)));
    control(&mut right);
    let w = right.min_rect().left() - r.left() - 12.0;
    if detail.is_empty() {
        text(ui, pos2(r.left(), r.center().y - 9.5), title, 14.0, th().text, w);
    } else {
        text(ui, pos2(r.left(), r.top() + 8.0), title, 14.0, th().text, w);
        text(ui, pos2(r.left(), r.top() + 28.0), detail, 12.0, th().muted, w);
    }
}

/// Como `row`, con un interruptor. Toda la fila responde.
fn toggle(ui: &mut Ui, on: &mut bool, title: &str, detail: &str) -> bool {
    ui.add_space(if detail.is_empty() { 11.0 } else { 7.0 });
    let changed = switch_row(ui, on, title, detail);
    ui.add_space(if detail.is_empty() { 11.0 } else { 5.0 });
    changed
}

fn field(ui: &mut Ui, title: &str, value: &mut String, secret: bool) {
    row(ui, title, "", |ui| {
        let w = (ui.available_width() * 0.6).min(330.0);
        ui.add(egui::TextEdit::singleline(value).password(secret).desired_width(w).margin(vec2(8.0, 6.0)));
    });
}

// ── Apartados ──

fn general(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let youtube = app.youtube();
    let fused = app.config.fused;
    let both = app.linked(Service::Spotify) && app.linked(Service::Youtube);
    group(ui, "Tus cuentas", |ui| {
        for s in [Service::Spotify, Service::Youtube] {
            account(app, ui, s, actions);
            divider(ui);
        }
        if both {
            let mut on = fused;
            if toggle(ui, &mut on, "Fusionar servicios", "Junta tus playlists, las búsquedas, las recomendaciones y la cola.") {
                actions.push(Action::Fuse(on));
            }
        } else {
            row(ui, "Fusionar servicios", "Conecta los dos para poder juntarlos.", |_| {});
        }
        divider(ui);
        // De derecha a izquierda.
        let order = [Service::Youtube, Service::Spotify];
        if fused {
            row(ui, "Servicio preferido", "El que suena si una canción está en los dos.", |ui| {
                for s in order {
                    if chip(ui, s.name(), app.config.preferred == s).clicked() {
                        actions.push(Action::Prefer(s));
                    }
                }
            });
        } else {
            row(ui, "Escuchar con", "", |ui| {
                for s in order {
                    if chip(ui, s.name(), app.config.service == s).clicked() {
                        actions.push(Action::Service(s));
                    }
                }
            });
        }
    });
    group(ui, "Tu DJ", |ui| {
        let detail = "Envía nombres de artistas a MusicBrainz y ListenBrainz, no tu cuenta.";
        if toggle(ui, &mut app.config.similar_artists, "Incluir artistas parecidos", detail) {
            app.config.save();
        }
    });

    group(ui, "Actualizaciones", |ui| {
        row(ui, &format!("MicroMusic {}", env!("CARGO_PKG_VERSION")), "", |ui| {
            if ui.add_enabled(!app.checking, egui::Button::new(if app.checking { "Buscando…" } else { "Buscar ahora" })).clicked() {
                actions.push(Action::CheckUpdates);
            }
            if ui.button("Ver novedades").clicked() {
                actions.push(Action::Dialog(Dialog::News(crate::news::latest())));
            }
        });
        divider(ui);
        if toggle(ui, &mut app.config.check_updates, "Avisarme cuando haya una versión nueva", "") {
            app.config.save();
        }
    });
    ui.label(muted(if fused {
        "MicroMusic no es un producto de Spotify, de YouTube ni de Google. Un cambio de YouTube puede hacer que deje de sonar hasta la siguiente actualización."
    } else if youtube {
        "MicroMusic no es un producto de YouTube ni de Google. Un cambio suyo puede hacer que deje de sonar hasta la siguiente actualización."
    } else {
        "Contenido servido por Spotify. MicroMusic no es un producto de Spotify."
    }).size(12.0));
}

/// La cuenta de un servicio: quién eres y cómo entrar o salir.
fn account(app: &MicroMusicApp, ui: &mut Ui, s: Service, actions: &mut Actions) {
    let tube = s == Service::Youtube;
    let entering = app.login_pending && app.login_of == s;
    let (fused, linked) = (app.config.fused, app.linked(s));
    let user = match (fused, tube) {
        (true, true) => app.tube_user.as_ref(),
        (true, false) => app.user.as_ref(),
        _ => app.user.as_ref().filter(|_| app.config.service == s),
    };
    let detail = match user {
        _ if entering && tube => "Entra en la ventana de Google…",
        _ if entering => "Acepta en el navegador…",
        _ if !linked => "Sin conectar",
        Some(u) => name_of(u),
        None => "Conectada",
    };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    marks::service(ui.painter(), pos2(r.left() + marks::SIZE / 2.0, r.center().y), s, 1.0);
    let mut inner = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(r.left() + marks::SIZE + 14.0, r.top()), r.max)));
    row(&mut inner, s.name(), detail, |ui| {
        if entering {
            ui.spinner();
        } else if !linked {
            if primary_button(ui, "Conectar").clicked() {
                actions.push(Action::Link(s));
            }
        } else {
            if ui.button("Cerrar sesión").on_hover_text("También borra tus estadísticas de este servicio").clicked() {
                actions.push(Action::Unlink(s));
            }
            // El permiso de Spotify dura 6 meses.
            if !tube && (fused || app.config.service == s) && ui.button("Renovar acceso").on_hover_text("El permiso dura 6 meses. Renovarlo vuelve a empezar la cuenta.").clicked() {
                actions.push(Action::Login);
            }
        }
    });
}

pub(crate) fn name_of(u: &User) -> &str {
    u.display_name.as_deref().filter(|n| !n.is_empty()).unwrap_or(&u.id)
}

fn look(app: &mut MicroMusicApp, ui: &mut Ui) {
    group(ui, "Colores", |ui| {
        ui.add_space(12.0);
        palettes(app, ui);
        ui.add_space(8.0);
    });
    group(ui, "Barra lateral", |ui| {
        if toggle(ui, &mut app.config.nav_small, "Mostrar solo los iconos", "") {
            app.config.save();
        }
    });
}

/// Un círculo por paleta (fondo y acento); se aplica al pulsarlo.
pub(crate) fn palettes(app: &mut MicroMusicApp, ui: &mut Ui) {
    let current = themes::find(&app.config.palette);
    let mut chosen = None;
    let mut shown = current.name;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        for p in &themes::PALETTES {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(46.0), Sense::click());
            let on = p.id == current.id;
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, p.name));
            let t = p.theme();
            let (c, paint) = (r.center(), ui.painter());
            paint.circle_filled(c, 17.0, t.bg);
            // Media luna con el acento.
            let half = (0..=24).map(|i| c + Vec2::angled((-45.0 + 180.0 * i as f32 / 24.0).to_radians()) * 17.0).collect();
            paint.add(egui::Shape::convex_polygon(half, t.accent, Stroke::NONE));
            paint.circle_stroke(c, 17.0, Stroke::new(1.0_f32, th().text.gamma_multiply(0.25)));
            if on || resp.hovered() || resp.has_focus() {
                paint.circle_stroke(c, 21.5, Stroke::new(2.0_f32, if on { th().accent } else { th().muted }));
            }
            if resp.hovered() {
                shown = p.name;
            }
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                chosen = Some(p.id);
            }
        }
    });
    ui.add_space(6.0);
    ui.label(shown);
    if let Some(id) = chosen {
        app.config.palette = id.to_owned();
        app.config.save();
        crate::views::apply_palette(ui.ctx(), id);
    }
}

fn player(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    if app.youtube() || app.config.fused {
        group(ui, if app.config.fused { "Sonido de YouTube Music" } else { "Sonido" }, |ui| {
            let mut on = app.config.youtube_even;
            if toggle(ui, &mut on, "Igualar entre canciones", "Todas al mismo nivel, el que usa Spotify.") {
                app.set_even(on);
            }
            divider(ui);
            let detail = if app.config.fused { "Entre dos de Spotify lo decide Spotify." } else { "Mezcla el final de cada canción con la siguiente." };
            row(ui, "Crossfade", detail, |ui| {
                let s = app.config.crossfade;
                ui.add_sized(vec2(64.0, 20.0), egui::Label::new(if s == 0 { "Apagado".to_owned() } else { format!("{s} s") }));
                ui.spacing_mut().slider_width = 150.0;
                let r = ui.add(egui::Slider::new(&mut app.config.crossfade, 0..=12).show_value(false));
                if app.config.crossfade != s {
                    app.apply_cross();
                }
                if r.drag_stopped() || r.lost_focus() || r.changed() && !r.dragged() {
                    app.config.save();
                }
            });
        });
    }
    if app.youtube() {
        return;
    }
    let state = match (app.soloist.is_some(), app.sol.connected, app.sol.logged_in, app.sol.is_active) {
        _ if app.updating => "Actualizando…",
        (false, ..) => "Detenido",
        (true, false, ..) => "Arrancando…",
        (true, true, false, _) => "Esperando emparejamiento",
        (true, true, true, false) => "Listo",
        (true, true, true, true) => "Activo",
    };
    let missing = app.config.soloist_path.trim().is_empty();
    group(ui, "En este PC", |ui| {
        let detail = if app.sol.message == state { "" } else { app.sol.message.as_str() };
        row(ui, state, detail, |ui| {
            if app.soloist.is_some() {
                if ui.button("Detener").clicked() {
                    actions.push(Action::StopSoloist);
                }
                if ui.button("Reiniciar").clicked() {
                    actions.push(Action::StartSoloist);
                }
            } else if !missing && ui.button("Arrancar").clicked() {
                actions.push(Action::StartSoloist);
            }
        });
        divider(ui);
        let left = match app.sol.days_left {
            Some(d) => format!("La actual caduca en {d} días."),
            None => String::new(),
        };
        row(ui, "Versión del reproductor", &left, |ui| {
            if ui.add_enabled(!app.updating, egui::Button::new(if missing { "Descargar" } else { "Actualizar" })).clicked() {
                actions.push(Action::UpdateSoloist);
            }
        });
        divider(ui);
        if toggle(ui, &mut app.config.auto_update_soloist, "Renovarlo automáticamente", "Spotify lo hace caducar cada 90 días.") {
            app.config.save();
        }
    });

    group(ui, if app.config.fused { "Sonido de Spotify" } else { "Sonido" }, |ui| {
        row(ui, "Igualar entre canciones", "", |ui| {
            let label = |n: &str| match n {
                "off" => "Desactivado",
                "quiet" => "Suave",
                "normal" => "Normal",
                "loud" => "Alto",
                _ => "Automático",
            };
            let old = app.draft.normalization.clone();
            egui::ComboBox::from_id_salt("norm").selected_text(label(&old)).show_ui(ui, |ui| {
                for n in ["auto", "off", "quiet", "normal", "loud"] {
                    ui.selectable_value(&mut app.draft.normalization, n.to_owned(), label(n));
                }
            });
            if old != app.draft.normalization {
                actions.push(Action::SaveSettings);
            }
        });
        divider(ui);
        if app.soloist.as_ref().is_some_and(|s| !s.can_exclusive) {
            row(ui, "Modo exclusivo", "Necesita un reproductor más nuevo: pulsa «Actualizar», arriba.", |_| {});
            return;
        }
        if app.config.fused {
            row(ui, "Modo exclusivo", "No se puede con los servicios fusionados: YouTube Music se quedaría sin sonido.", |_| {});
            return;
        }
        let mut on = app.config.exclusive;
        if toggle(ui, &mut on, "Modo exclusivo", "Los demás programas se quedan sin sonido y el ecualizador no actúa.") {
            actions.push(Action::Exclusive(on));
        }
    });
}

fn connection(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    group(ui, "Tus códigos de Spotify", |ui| {
        row(ui, "Guía paso a paso", "Te lleva a cada página y te dice qué copiar.", |ui| {
            if ui.button("Abrir").clicked() {
                actions.push(Action::OpenSetup);
            }
        });
        divider(ui);
        field(ui, "Client ID", &mut app.draft.client_id, false);
        divider(ui);
        field(ui, "API key de Soloist", &mut app.draft.soloist_api_key, true);
        divider(ui);
        row(ui, "Redirect URI", crate::auth::REDIRECT_URI, |ui| {
            if ui.button("Copiar").clicked() {
                ui.ctx().copy_text(crate::auth::REDIRECT_URI.to_owned());
            }
        });
        divider(ui);
        row(ui, "Panel de desarrollador", "", |ui| {
            ui.hyperlink_to("API key", "https://developer.spotify.com/dashboard/soloist");
            ui.label(muted("·"));
            ui.hyperlink_to("Client ID", "https://developer.spotify.com/dashboard");
        });
    });
    group(ui, "Este PC", |ui| {
        field(ui, "Nombre en Spotify", &mut app.draft.device_name, false);
        divider(ui);
        field(ui, "Ruta de soloist.exe", &mut app.draft.soloist_path, false);
    });
    ui.horizontal(|ui| {
        let (c, d) = (&app.config, &app.draft);
        let same = (&c.client_id, &c.soloist_api_key, &c.device_name, &c.soloist_path) == (&d.client_id, &d.soloist_api_key, &d.device_name, &d.soloist_path);
        ui.add_enabled_ui(!same, |ui| {
            if primary_button(ui, "Guardar").clicked() {
                actions.push(Action::SaveSettings);
            }
        });
        ui.label(muted("Se guardan sin cifrar en %APPDATA%\\MicroMusic, en este PC.").size(12.0));
    });
}

fn keys(ui: &mut Ui) {
    let list = |ui: &mut Ui, title: &str, keys: &[(&str, &str)]| {
        group(ui, title, |ui| {
            for (i, (key, what)) in keys.iter().enumerate() {
                if i > 0 {
                    divider(ui);
                }
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
                text(ui, pos2(r.left(), r.center().y - 9.5), what, 14.0, th().text, r.width() * 0.6);
                ui.painter().text(pos2(r.right(), r.center().y), Align2::RIGHT_CENTER, key, FontId::proportional(13.0), th().muted);
            }
        });
    };
    list(ui, "Reproducción", &[
        ("Espacio", "Reproducir o pausar"),
        ("Ctrl + ← / →", "Canción anterior o siguiente"),
        ("Mayús + ← / →", "Retroceder o avanzar 5 s"),
        ("Ctrl + ↑ / ↓", "Volumen"),
        ("M", "Silenciar"),
        ("Ctrl + S", "Aleatorio"),
        ("Ctrl + R", "Repetir"),
    ]);
    list(ui, "Navegación", &[
        ("Ctrl + K", "Buscar"),
        ("Ctrl + N", "Nueva playlist"),
        ("Q", "Cola"),
        ("Alt + ← / →", "Atrás o adelante"),
        ("F11", "Pantalla completa"),
    ]);
}

// ── Ecualizador ──

fn equalizer(app: &mut MicroMusicApp, ui: &mut Ui) {
    let mut save = false;
    group(ui, "", |ui| save = tuning(app, ui, "Activado", 216.0));
    group(ui, "Presets", |ui| save |= presets(app, ui));
    apply(app, save);
}

/// Ancho del panel, con sus márgenes.
pub(crate) const EQ_POPUP: f32 = 420.0;

/// Lo mismo, en el panel que se abre desde la barra inferior.
pub(crate) fn equalizer_popup(app: &mut MicroMusicApp, ui: &mut Ui) {
    egui::Frame::default().inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.set_width(EQ_POPUP - 40.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut save = tuning(app, ui, "Ecualizador", 184.0);
        divider(ui);
        save |= presets(app, ui);
        apply(app, save);
    });
}

fn apply(app: &mut MicroMusicApp, save: bool) {
    if save {
        app.config.save();
    }
    app.apply_eq();
}

/// El interruptor y las bandas. `true` si hay algo que guardar.
fn tuning(app: &mut MicroMusicApp, ui: &mut Ui, name: &str, height: f32) -> bool {
    let mut save = false;
    if toggle(ui, &mut app.config.eq_on, name, "Cambia solo lo que suena en este PC.") {
        save = true;
    }
    if app.config.eq_on && app.is_exclusive() {
        ui.label("No actúa mientras el modo exclusivo esté activado, en Ajustes › Reproductor.");
        ui.add_space(10.0);
    } else if app.config.eq_on && app.audio.status() == Status::Failed {
        ui.label("Windows no deja ecualizar el reproductor en este equipo. La música sigue sonando normal.");
        ui.add_space(10.0);
    }
    divider(ui);
    ui.add_space(12.0);
    save |= bands(ui, &mut app.config.eq, app.config.eq_on, height);
    ui.add_space(10.0);
    save
}

/// Elegir, borrar y guardar presets. `true` si hay algo que guardar.
fn presets(app: &mut MicroMusicApp, ui: &mut Ui) -> bool {
    let mut save = false;
    ui.add_space(12.0);
    let mut remove = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        let flat = EqPreset { name: "Plano".into(), gains: [0.0; 10] };
        let mut pick = |ui: &mut Ui, p: &EqPreset, eq: &mut Gains| {
            let on = *eq == p.gains;
            if chip(ui, &p.name, on).clicked() {
                *eq = p.gains;
                save = true;
            }
            on
        };
        pick(ui, &flat, &mut app.config.eq);
        for (i, p) in app.config.eq_presets.iter().enumerate() {
            // La ✕ solo sale en el elegido: así no se borra otro sin querer.
            if pick(ui, p, &mut app.config.eq) {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                if icon_at(ui, r, ic::CLOSE, 10.0, th().muted, &format!("Borrar «{}»", p.name)).clicked() {
                    remove = Some(i);
                }
            }
        }
    });
    if let Some(i) = remove {
        app.config.eq_presets.remove(i);
        save = true;
    }
    ui.add_space(12.0);
    divider(ui);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), ROW), Layout::left_to_right(Align::Center), |ui| {
        let name = &mut app.eq_name;
        let edit = ui.add(egui::TextEdit::singleline(name).hint_text("Nombre del preset").char_limit(24).desired_width(200.0).margin(vec2(8.0, 6.0)));
        let ready = can_save(&app.config.eq_presets, name);
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let click = ui.add_enabled(ready, egui::Button::new("Guardar")).clicked();
        if ready && (click || enter) {
            store(&mut app.config.eq_presets, name.trim(), app.config.eq);
            name.clear();
            save = true;
        }
        let used = app.config.eq_presets.len();
        let full = used >= MAX_PRESETS;
        let hint = if full { "5 de 5. Borra uno para guardar otro.".to_owned() } else { format!("{used} de {MAX_PRESETS}") };
        ui.add(egui::Label::new(muted(hint).size(12.0)).truncate());
    });
    save
}

/// Con el máximo alcanzado solo se puede reemplazar uno que ya exista.
fn can_save(list: &[EqPreset], name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name != "Plano" && (list.len() < MAX_PRESETS || list.iter().any(|p| p.name == name))
}

fn store(list: &mut Vec<EqPreset>, name: &str, gains: Gains) {
    if !can_save(list, name) {
        return;
    }
    match list.iter_mut().find(|p| p.name == name) {
        Some(p) => p.gains = gains,
        None => list.push(EqPreset { name: name.to_owned(), gains }),
    }
}

/// Una barra por banda. `true` al terminar de mover alguna.
fn bands(ui: &mut Ui, gains: &mut Gains, on: bool, height: f32) -> bool {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let left = area.left() + 34.0;
    let w = (area.right() - left) / BANDS.len() as f32;
    let (top, bottom) = (area.top() + 24.0, area.bottom() - 28.0);
    let y_of = |db: f32| egui::remap(db, -RANGE..=RANGE, bottom..=top);
    for db in [RANGE, 0.0, -RANGE] {
        let label = if db > 0.0 { format!("+{db}") } else { format!("{db}") };
        ui.painter().text(pos2(area.left(), y_of(db)), Align2::LEFT_CENTER, label, FontId::proportional(11.5), th().muted);
    }
    ui.painter().hline(left..=area.right(), y_of(0.0), Stroke::new(1.0_f32, th().text.gamma_multiply(0.10)));
    let mut done = false;
    for (i, (hz, g)) in BANDS.iter().zip(gains.iter_mut()).enumerate() {
        let x = left + (i as f32 + 0.5) * w;
        let column = Rect::from_min_max(pos2(x - w / 2.0, top - 10.0), pos2(x + w / 2.0, bottom + 10.0));
        let sense = if on { Sense::click_and_drag() } else { Sense::hover() };
        let resp = ui.interact(column, ui.id().with(("band", i)), sense);
        let name = if *hz >= 1000.0 { format!("{}k", hz / 1000.0) } else { format!("{hz}") };
        resp.widget_info(|| egui::WidgetInfo::slider(on, *g as f64, format!("{name} Hz")));
        if resp.double_clicked() {
            *g = 0.0;
            done = true;
        } else if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
            // De medio en medio dB, con un poco de imán en el cero.
            let db = egui::remap_clamp(p.y, top..=bottom, RANGE..=-RANGE);
            *g = if db.abs() < 0.7 { 0.0 } else { (db * 2.0).round() / 2.0 };
        }
        if resp.has_focus() {
            let step = ui.input(|i| i.num_presses(egui::Key::ArrowUp) as f32 - i.num_presses(egui::Key::ArrowDown) as f32);
            if step != 0.0 {
                *g = (*g + step * 0.5).clamp(-RANGE, RANGE);
                done = true;
            }
        }
        done |= resp.drag_stopped() || resp.clicked();
        let hot = on && (resp.hovered() || resp.dragged() || resp.has_focus());
        let paint = ui.painter();
        let fade = if on { 1.0 } else { 0.4 };
        let track = Rect::from_x_y_ranges(x - 2.0..=x + 2.0, top..=bottom);
        paint.rect_filled(track, 2.0, th().selected);
        let (zero, y) = (y_of(0.0), y_of(*g));
        paint.rect_filled(Rect::from_x_y_ranges(x - 2.0..=x + 2.0, zero.min(y)..=zero.max(y)), 2.0, th().accent.gamma_multiply(fade));
        paint.circle_filled(pos2(x, y), if hot { 8.0 } else { 7.0 }, th().field);
        paint.circle_filled(pos2(x, y), if hot { 8.0 } else { 7.0 }, th().text.gamma_multiply(fade));
        paint.text(pos2(x, area.bottom() - 6.0), Align2::CENTER_BOTTOM, name, FontId::proportional(11.5), th().muted);
        if *g != 0.0 || hot {
            let v = if *g > 0.0 { format!("+{g}") } else { format!("{g}") };
            paint.text(pos2(x, area.top()), Align2::CENTER_TOP, v, FontId::proportional(11.5), th().text.gamma_multiply(fade));
        }
        if on {
            resp.on_hover_cursor(CursorIcon::ResizeVertical);
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_five_presets() {
        let mut l = Vec::new();
        for n in ["a", "b", "c", "d", "e", "f", "", "Plano"] {
            store(&mut l, n, [1.0; 10]);
        }
        assert_eq!(l.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d", "e"]);
        // Con el mismo nombre se reemplaza, también estando lleno.
        store(&mut l, "c", [2.0; 10]);
        assert_eq!((l.len(), l[2].gains), (5, [2.0; 10]));
    }
}
