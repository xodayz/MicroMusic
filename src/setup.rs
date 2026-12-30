//! Guía de la primera vez: lleva de la mano desde cero hasta que suena la música.
//!
//! Se abre sola mientras no se haya terminado (o saltado) y recuerda el paso por si se cierra
//! la app a medias. Con YouTube Music solo hay que entrar en la cuenta. Los dibujos imitan las páginas de Spotify y señalan dónde pulsar.

use crate::app::MicroMusicApp;
use crate::auth::REDIRECT_URI;
use crate::config::Service;
use crate::themes::{th, DANGER};
use crate::settings::palettes;
use crate::views::{bold, logo, muted, primary_button};
use egui::{pos2, vec2, Align, Align2, Color32, FontFamily, FontId, Layout, Painter, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, Ui};
use std::time::{Duration, Instant};

const DASHBOARD: &str = "https://developer.spotify.com/dashboard";
const CREATE: &str = "https://developer.spotify.com/dashboard/create";
const SOLOIST: &str = "https://developer.spotify.com/dashboard/soloist";
const DESCRIPTION: &str = "Mi reproductor de musica personal";

const TITLES: [&str; 8] = [
    "Bienvenida",
    "Entra en la página de Spotify",
    "Rellena el formulario",
    "Copia tu Client ID",
    "Conecta tu cuenta",
    "Crea tu clave de sonido",
    "Empareja este PC",
    "¡Todo listo!",
];
const LAST: usize = TITLES.len() - 1;
const LOGIN: usize = 4;

#[derive(Default)]
pub struct Setup {
    pub step: usize,
    /// Aún no se ha dicho de dónde sale la música.
    undecided: bool,
    /// Qué botón "Copiar" se acaba de pulsar, para enseñar "Copiado".
    copied: Option<(&'static str, Instant)>,
}

impl Setup {
    pub fn at(step: usize) -> Self {
        Self { step: step.min(LAST), ..Default::default() }
    }

    /// La primera vez hay que elegir servicio.
    pub fn first() -> Self {
        Self { undecided: true, ..Default::default() }
    }
}

/// Dice qué está mal en el Client ID, en palabras normales.
fn check_client_id(v: &str) -> Result<(), &'static str> {
    let v = v.trim();
    if v.is_empty() {
        Err("Pega aquí el Client ID")
    } else if v.contains("://") {
        Err("Eso es una dirección web. El Client ID son 32 letras y números")
    } else if v.len() == 32 && v.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(())
    } else if v.chars().all(|c| c.is_ascii_hexdigit()) {
        Err("Está incompleto o tiene letras de más: tienen que ser 32 exactas")
    } else {
        Err("Eso no parece el Client ID: son 32 letras y números, sin espacios")
    }
}

/// Lo mismo para la clave de Soloist. Su formato no es público: solo se descartan errores claros.
fn check_key(v: &str, client_id: &str) -> Result<(), &'static str> {
    let v = v.trim();
    if v.is_empty() {
        Err("Pega aquí la clave")
    } else if v == client_id.trim() {
        Err("Ese es el Client ID del paso anterior. Aquí va la clave de Soloist")
    } else if v.contains("://") || v.chars().any(char::is_whitespace) || v.len() < 16 {
        Err("Eso no parece la clave. Vuelve a copiarla entera desde la página")
    } else {
        Ok(())
    }
}

pub fn draw(app: &mut MicroMusicApp, ctx: &egui::Context) {
    let step = app.setup.as_ref().map_or(0, |s| s.step);
    let margin = |x: i8, y: i8| egui::Margin::symmetric(x, y);

    egui::TopBottomPanel::top("guia-pasos").show_separator_line(false).frame(egui::Frame::default().fill(th().sidebar).inner_margin(margin(28, 14))).show(ctx, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
            logo(ui, r);
            ui.label(bold("MicroMusic", 17.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(crate::frame::reserved(ui.ctx()));
                // Con YouTube Music hay un solo paso: no hace falta contarlos.
                if app.youtube() || app.setup.as_ref().is_some_and(|s| s.undecided) {
                    return;
                }
                if (1..LAST).contains(&step) {
                    ui.label(muted(format!("Paso {step} de {}", LAST - 1)));
                }
                // Una barrita por paso.
                let (r, _) = ui.allocate_exact_size(vec2((LAST - 1) as f32 * 34.0, 6.0), Sense::hover());
                for i in 1..LAST {
                    let b = Rect::from_min_size(r.min + vec2((i - 1) as f32 * 34.0, 0.0), vec2(28.0, 6.0));
                    ui.painter().rect_filled(b, 3.0, if i <= step { th().accent } else { th().selected });
                }
            });
        });
    });

    let blocked = blocked(app, step);
    egui::TopBottomPanel::bottom("guia-botones").show_separator_line(false).frame(egui::Frame::default().fill(th().sidebar).inner_margin(margin(28, 14))).show(ctx, |ui| {
        ui.horizontal(|ui| {
            if step > 0 && ui.add(egui::Button::new("Atrás").min_size(vec2(90.0, 34.0))).clicked() {
                go(app, if app.youtube() { if step == LAST { LOGIN } else { 0 } } else { step - 1 });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = match step {
                    0 => "Empezar",
                    LAST => "Ir a mi música",
                    _ => "Siguiente",
                };
                ui.add_enabled_ui(blocked.is_none(), |ui| {
                    if primary_button(ui, label).clicked() {
                        next(app, step);
                    }
                });
                match blocked {
                    Some(why) => {
                        ui.label(muted(why));
                    }
                    None if step == 0 && !app.youtube() => {
                        if ui.link("Ya sé configurarlo, saltar la guía").clicked() {
                            finish(app);
                            app.navigate(crate::app::View::Settings);
                        }
                    }
                    None => {}
                }
                if step == 6 && blocked.is_some() && ui.link("Hacerlo más tarde").clicked() {
                    go(app, LAST);
                }
            });
        });
    });

    egui::CentralPanel::default().frame(egui::Frame::default().fill(th().bg).inner_margin(margin(28, 20))).show(ctx, |ui| {
        ScrollArea::vertical().id_salt(("guia", step)).auto_shrink([false, false]).show(ui, |ui| match step {
            0 => welcome(app, ui),
            LOGIN if app.youtube() => login_google(app, ui),
            LAST => done(app, ui),
            _ => {
                ui.label(bold(TITLES[step], 27.0));
                ui.add_space(10.0);
                let gap = 28.0;
                let w = (ui.available_width() - gap - 10.0) / 2.0;
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    let side = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
                        ui.allocate_ui_with_layout(vec2(w, 10.0), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(w);
                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                            add(ui);
                        });
                    };
                    side(ui, &mut |ui| match step {
                        1 => step_open(ui),
                        2 => step_form(app, ui),
                        3 => step_client_id(app, ui),
                        4 => step_login(app, ui),
                        5 => step_key(app, ui),
                        _ => step_pair(app, ui),
                    });
                    side(ui, &mut |ui| {
                        match step {
                            1 => mock_dashboard(ui),
                            2 => mock_form(ui),
                            3 => mock_client_id(ui),
                            4 => mock_consent(ui),
                            5 => mock_key(ui),
                            _ => mock_phone(ui, &app.config.device_name),
                        }
                        ui.label(muted("Dibujo orientativo: la página real puede variar un poco.").size(12.0));
                    });
                });
            }
        });
    });
}

/// Motivo por el que todavía no se puede avanzar.
fn blocked(app: &MicroMusicApp, step: usize) -> Option<&'static str> {
    match step {
        0 if app.setup.as_ref().is_some_and(|s| s.undecided) => Some("Elige uno para empezar"),
        3 => check_client_id(&app.draft.client_id).err().map(|_| "Falta pegar el Client ID"),
        4 if app.user.is_none() => Some("Falta entrar con tu cuenta"),
        5 => check_key(&app.draft.soloist_api_key, &app.config.client_id).err().map(|_| "Falta pegar la clave"),
        6 if !app.sol.logged_in => Some("Esperando el emparejamiento"),
        _ => None,
    }
}

fn go(app: &mut MicroMusicApp, step: usize) {
    app.cancel_login();
    app.setup = Some(Setup::at(step));
    app.config.setup_step = step;
    app.draft.setup_step = step;
    app.config.save();
}

fn next(app: &mut MicroMusicApp, step: usize) {
    if app.youtube() && step != LAST {
        return go(app, if step == 0 { LOGIN } else { LAST });
    }
    match step {
        3 => {
            let id = app.draft.client_id.trim().to_owned();
            // Con otro Client ID la sesión anterior ya no vale.
            if id != app.config.client_id && app.api.is_some() {
                app.logout();
            }
            app.config.client_id = id.clone();
            app.draft.client_id = id;
        }
        5 => {
            let key = app.draft.soloist_api_key.trim().to_owned();
            let changed = key != app.config.soloist_api_key;
            app.config.soloist_api_key = key.clone();
            app.draft.soloist_api_key = key;
            app.config.save();
            ensure_player(app);
            if changed || app.soloist.is_none() {
                app.start_soloist();
            }
        }
        LAST => {
            finish(app);
            return;
        }
        _ => {}
    }
    go(app, step + 1);
}

/// Descarga el reproductor si el instalador no pudo hacerlo.
pub fn ensure_player(app: &mut MicroMusicApp) {
    if app.config.soloist_path.trim().is_empty() {
        app.update_soloist();
    }
}

fn finish(app: &mut MicroMusicApp) {
    app.setup = None;
    app.config.setup_done = true;
    app.config.setup_step = 0;
    app.draft = app.config.clone();
    app.config.save();
    app.navigate(crate::app::View::Home);
}

// ───────────────────────────── Piezas ─────────────────────────────

/// Círculo con número: el mismo que sale en el dibujo.
fn number(p: &Painter, center: Pos2, r: f32, n: usize) {
    p.circle_filled(center, r, th().accent);
    p.text(center, Align2::CENTER_CENTER, n, FontId::new(r * 1.25, FontFamily::Name("bold".into())), th().on_accent);
}

/// Instrucción numerada.
fn item(ui: &mut Ui, n: usize, text: &str, extra: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
        number(ui.painter(), r.center(), 13.0, n);
        ui.vertical(|ui| {
            ui.add_space(4.0);
            ui.label(RichText::new(text).size(15.0).line_height(Some(20.0)));
            extra(ui);
        });
    });
    ui.add_space(4.0);
}

fn note(ui: &mut Ui, text: &str) {
    egui::Frame::default().fill(th().banner).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).line_height(Some(19.0)));
    });
}

fn open_button(ui: &mut Ui, label: &str, url: &str) {
    if primary_button(ui, label).on_hover_text(url).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

/// Dato que hay que copiar en la página, con su botón.
fn copy_row(app: &mut MicroMusicApp, ui: &mut Ui, value: &'static str) {
    ui.horizontal(|ui| {
        egui::Frame::default().fill(th().field).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.set_width((ui.available_width() - 110.0).max(120.0));
            ui.add(egui::Label::new(bold(value, 13.5)).truncate());
        });
        let Some(s) = &mut app.setup else { return };
        let done = s.copied.is_some_and(|(v, t)| v == value && t.elapsed() < Duration::from_secs(2));
        if ui.add(egui::Button::new(if done { "¡Copiado!" } else { "Copiar" }).min_size(vec2(82.0, 32.0))).clicked() {
            ui.ctx().copy_text(value.to_owned());
            s.copied = Some((value, Instant::now()));
            ui.ctx().request_repaint_after(Duration::from_millis(2100));
        }
    });
}

/// Casilla para pegar una clave, con botón "Pegar" y corrección al momento.
fn paste_field(ui: &mut Ui, value: &mut String, hint: &str, secret: bool, check: Result<(), &'static str>) {
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .password(secret)
                .margin(egui::Margin::symmetric(10, 9))
                .desired_width(ui.available_width() - 110.0),
        );
        if ui.add(egui::Button::new("Pegar").min_size(vec2(82.0, 34.0))).clicked() {
            value.clear();
            r.request_focus();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
    });
    match check {
        Ok(()) => ui.label(bold("✔ Perfecto. Pulsa «Siguiente».", 14.0).color(th().accent)),
        Err(_) if value.trim().is_empty() => ui.label(""),
        Err(e) => ui.label(RichText::new(e).color(if th().light { DANGER } else { th().playing })),
    };
}

// ───────────────────────────── Pasos ─────────────────────────────

/// Tarjeta grande para elegir. `true` si se acaba de pulsar.
fn choice(ui: &mut Ui, w: f32, title: &str, detail: &str, on: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 78.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, title));
    let fill = if on || resp.hovered() { th().selected } else { th().field };
    ui.painter().rect_filled(r, 10.0, fill);
    if on {
        ui.painter().rect_stroke(r, 10.0, Stroke::new(2.0_f32, th().accent), egui::StrokeKind::Inside);
    }
    let bold_font = FontId::new(18.0, FontFamily::Name("bold".into()));
    ui.painter().text(r.min + vec2(18.0, 16.0), Align2::LEFT_TOP, title, bold_font, th().text);
    ui.painter().text(r.min + vec2(18.0, 44.0), Align2::LEFT_TOP, detail, FontId::proportional(13.0), th().muted);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// El único paso de YouTube Music.
fn login_google(app: &mut MicroMusicApp, ui: &mut Ui) {
    ui.set_max_width(560.0);
    ui.label(bold(TITLES[LOGIN], 27.0));
    ui.add_space(10.0);
    if let Some(u) = &app.user {
        ui.label(bold(format!("✔ Conectado como {}", crate::settings::name_of(u)), 18.0).color(th().accent));
        ui.label("Pulsa «Siguiente» para continuar.");
        return;
    }
    let (mut start, mut cancel) = (false, false);
    item(ui, 1, "Pulsa este botón. Se abrirá una ventana de Google:", |ui| {
        if app.login_pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Esperando a que entres…");
            });
            cancel = ui.button("Cancelar").clicked();
        } else {
            start = primary_button(ui, "Entrar con Google").clicked();
        }
    });
    item(ui, 2, "Entra con la cuenta que tiene Premium.", |_| {});
    item(ui, 3, "La ventana se cierra sola al terminar.", |_| {});
    ui.add_space(8.0);
    ui.label(muted("La sesión se guarda cifrada en este PC, como en un navegador. Se borra al cerrar sesión en Ajustes."));
    ui.label(muted("MicroMusic no es un producto de YouTube ni de Google. Un cambio suyo puede hacer que deje de sonar hasta la siguiente actualización."));
    if start {
        app.login();
    }
    if cancel {
        app.cancel_login();
    }
}

fn welcome(app: &mut MicroMusicApp, ui: &mut Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(26.0);
        let (r, _) = ui.allocate_exact_size(vec2(92.0, 92.0), Sense::hover());
        logo(ui, r);
        ui.add_space(12.0);
        ui.label(bold("Te damos la bienvenida a MicroMusic", 28.0));
        ui.label(muted("¿Dónde tienes tu música? Puedes cambiarlo después en Ajustes.").size(15.0));
        ui.add_space(20.0);
        let w = 520.0_f32.min(ui.available_width());
        let undecided = app.setup.as_ref().is_some_and(|s| s.undecided);
        let mut chosen = None;
        ui.allocate_ui_with_layout(vec2(w, 10.0), Layout::left_to_right(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            for (s, detail) in [(Service::Spotify, "6 pasos, una sola vez"), (Service::Youtube, "Entras con tu cuenta y ya está")] {
                if choice(ui, (w - 14.0) / 2.0, s.name(), detail, !undecided && app.config.service == s) {
                    chosen = Some(s);
                }
            }
        });
        if let Some(s) = chosen {
            app.set_service(s);
            app.setup = Some(Setup::at(0));
        }
        if undecided {
            return;
        }
        ui.add_space(20.0);
        ui.allocate_ui_with_layout(vec2(w, 10.0), Layout::top_down(Align::Min), |ui| {
            ui.label(bold("Ten a mano:", 16.0));
            if app.youtube() {
                ui.add_space(6.0);
                item(ui, 1, "Una cuenta con YouTube Music Premium o YouTube Premium.", |ui| {
                    ui.label(muted("Sin Premium la música no suena aquí."));
                });
                item(ui, 2, "Tu correo y contraseña de Google.", |ui| {
                    ui.label(muted("Los escribirás en la página de Google, no en MicroMusic."));
                });
                return;
            }
            ui.add_space(6.0);
            item(ui, 1, "Una cuenta de Spotify Premium.", |ui| {
                ui.label(muted("Con la cuenta gratis no funciona: lo exige Spotify."));
            });
            item(ui, 2, "Tu correo y contraseña de Spotify.", |ui| {
                ui.label(muted("Los escribirás en la web de Spotify, nunca aquí."));
            });
            item(ui, 3, "Tu móvil con la app de Spotify.", |ui| {
                ui.label(muted("Conectado a la misma Wi-Fi que este PC. Solo se usa en el último paso."));
            });
        });
    });
}

fn step_open(ui: &mut Ui) {
    ui.label("Spotify pide que cada persona cree su propio «permiso» gratis. Se hace en su web.");
    ui.add_space(4.0);
    item(ui, 1, "Abre la página de Spotify:", |ui| open_button(ui, "Abrir la página", DASHBOARD));
    item(ui, 2, "Entra con tu cuenta de siempre, la que tiene Premium.", |_| {});
    item(ui, 3, "Si te enseña unas condiciones, márcalas y acéptalas. Solo sale la primera vez.", |_| {});
    item(ui, 4, "Pulsa el botón «Create app».", |_| {});
    note(ui, "La página está en inglés, pero no hace falta entenderla: aquí te decimos qué pulsar.");
}

fn step_form(app: &mut MicroMusicApp, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Copia cada dato y pégalo en su casilla.");
        if ui.link("¿No ves el formulario?").clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(CREATE));
        }
    });
    ui.add_space(4.0);
    item(ui, 1, "En «App name»:", |ui| copy_row(app, ui, "MicroMusic"));
    item(ui, 2, "En «App description»:", |ui| copy_row(app, ui, DESCRIPTION));
    item(ui, 3, "En «Redirect URI» (tiene que ser idéntico):", |ui| copy_row(app, ui, REDIRECT_URI));
    item(ui, 4, "Marca la casilla «Web API».", |_| {});
    item(ui, 5, "Marca la casilla de las condiciones y pulsa «Save».", |_| {});
    note(ui, "«Website» se deja vacío. Si junto a «Redirect URI» hay un botón «Add», púlsalo después de pegar.");
}

fn step_client_id(app: &mut MicroMusicApp, ui: &mut Ui) {
    ui.label("Al guardar se abre la página de tu app. Ahí está tu Client ID: 32 letras y números.");
    ui.add_space(4.0);
    item(ui, 1, "Busca «Client ID» y cópialo entero.", |ui| {
        ui.label(muted("Si no lo ves, pulsa «Settings» o «Basic Information»."));
    });
    item(ui, 2, "Pégalo aquí:", |ui| {
        let check = check_client_id(&app.draft.client_id);
        paste_field(ui, &mut app.draft.client_id, "Client ID", false, check);
    });
    note(ui, "No confundas con «Client secret»: ese no se usa y no debes dárselo a nadie.");
}

fn step_login(app: &mut MicroMusicApp, ui: &mut Ui) {
    if let Some(u) = &app.user {
        ui.add_space(6.0);
        ui.label(bold(format!("✔ Conectado como {}", u.display_name.as_deref().unwrap_or(&u.id)), 18.0).color(th().accent));
        ui.label("Pulsa «Siguiente» para continuar.");
        return;
    }
    ui.label("Ahora dale permiso a MicroMusic para ver tu música.");
    ui.add_space(4.0);
    let mut start = false;
    let mut cancel = false;
    item(ui, 1, "Pulsa este botón. Se abrirá el navegador:", |ui| {
        if app.login_pending {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Esperando a que aceptes en el navegador…");
            });
            cancel = ui.button("Cancelar y volver a intentar").clicked();
        } else {
            start = primary_button(ui, "Entrar con Spotify").clicked();
        }
    });
    item(ui, 2, "En la página de Spotify, pulsa «Aceptar» («Agree»).", |_| {});
    item(ui, 3, "Cuando ponga «Sesión iniciada», vuelve aquí.", |_| {});
    if start {
        app.login();
    }
    if cancel {
        app.cancel_login();
    }
    ui.add_space(4.0);
    egui::CollapsingHeader::new(bold("¿Te sale un error en el navegador?", 14.5)).show(ui, |ui| {
        ui.label(RichText::new("• «Invalid client»: el Client ID está mal copiado. Pulsa «Atrás» y pégalo otra vez.").line_height(Some(19.0)));
        ui.label(RichText::new("• «Invalid redirect URI»: abre tu app en la página de Spotify, pulsa «Settings» o «Edit» y pega esto en «Redirect URI». Luego guarda:").line_height(Some(19.0)));
        copy_row(app, ui, REDIRECT_URI);
        ui.hyperlink_to("Abrir la página de Spotify", DASHBOARD);
    });
}

fn step_key(app: &mut MicroMusicApp, ui: &mut Ui) {
    ui.label("Falta la clave que permite que la música suene en este PC.");
    ui.add_space(4.0);
    item(ui, 1, "Abre la página de la clave:", |ui| open_button(ui, "Abrir la página", SOLOIST));
    item(ui, 2, "Si te enseña unas condiciones, acéptalas.", |_| {});
    item(ui, 3, "Pulsa el botón para generar la clave («Generate») y cópiala.", |_| {});
    item(ui, 4, "Pégala aquí:", |ui| {
        let check = check_key(&app.draft.soloist_api_key, &app.config.client_id);
        paste_field(ui, &mut app.draft.soloist_api_key, "Clave de Soloist", true, check);
    });
    note(ui, "Es personal, como una contraseña: no la compartas. Se queda guardada solo en este PC.");
}

fn step_pair(app: &mut MicroMusicApp, ui: &mut Ui) {
    if app.sol.logged_in {
        ui.add_space(6.0);
        ui.label(bold("✔ Este PC ya está emparejado", 18.0).color(th().accent));
        ui.label("Pulsa «Siguiente» para terminar.");
        return;
    }
    if app.updating {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Descargando el reproductor oficial de Spotify…");
        });
        return;
    }
    if app.config.soloist_path.trim().is_empty() {
        ui.label("No se pudo descargar el reproductor de Spotify. Comprueba tu conexión a internet.");
        if primary_button(ui, "Volver a intentar").clicked() {
            app.update_soloist();
        }
        return;
    }
    if !app.sol.connected {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(if app.sol.message.is_empty() { "Arrancando el reproductor…" } else { app.sol.message.as_str() });
        });
        if app.soloist.is_none() {
            ui.label("Si no arranca, pulsa «Atrás» y revisa la clave.");
            if ui.button("Volver a intentar").clicked() {
                app.start_soloist();
            }
        }
        return;
    }
    ui.label("Último paso: dile a Spotify que este PC es tuyo. Solo se hace una vez.");
    ui.add_space(4.0);
    item(ui, 1, "Abre Spotify en el móvil y pon cualquier canción.", |ui| {
        ui.label(muted("El móvil tiene que estar en la misma Wi-Fi que este PC."));
    });
    item(ui, 2, "Toca el icono de dispositivos (un altavoz con una pantalla), abajo.", |_| {});
    item(ui, 3, &format!("Elige «{}» en la lista.", app.config.device_name), |_| {});
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(muted("Esperando… En cuanto lo hagas, aquí saldrá un ✔."));
    });
    ui.add_space(4.0);
    note(ui, "Si Windows pregunta por el «Firewall», pulsa «Permitir». Si no, el móvil no verá este PC.");
    egui::CollapsingHeader::new(bold("¿No aparece en el móvil?", 14.5)).show(ui, |ui| {
        ui.label(RichText::new("• Mira que el móvil use la Wi-Fi y no los datos.").line_height(Some(19.0)));
        ui.label(RichText::new("• Si usas una VPN en el PC o en el móvil, apágala un momento.").line_height(Some(19.0)));
        ui.label(RichText::new("• Cierra Spotify en el móvil del todo y vuelve a abrirlo.").line_height(Some(19.0)));
        ui.label(RichText::new("• Las redes de invitados suelen bloquearlo: usa la Wi-Fi normal.").line_height(Some(19.0)));
        ui.label(RichText::new("• Si aparece pero no se conecta, la clave está mal copiada: pulsa «Atrás» y pégala otra vez.").line_height(Some(19.0)));
        if ui.button("Reiniciar el reproductor").clicked() {
            app.start_soloist();
        }
    });
}

fn done(app: &mut MicroMusicApp, ui: &mut Ui) {
    ui.label(bold(TITLES[LAST], 27.0));
    if app.youtube() {
        ui.label("Tu música de YouTube Music ya está aquí. Elige tus colores:");
    } else if app.sol.logged_in {
        ui.label("Ya puedes escuchar tu música sin abrir Spotify. Si quieres, elige tus colores:");
    } else {
        ui.label("Falta emparejar este PC para que suene aquí; te lo recordaremos arriba. Mientras, elige tus colores:");
    }
    ui.add_space(10.0);
    palettes(app, ui);
    ui.add_space(8.0);
    ui.label(muted(if app.youtube() {
        "Puedes cambiarlos cuando quieras en Ajustes."
    } else {
        "Puedes cambiarlos cuando quieras en Ajustes. Allí también está esta guía por si la necesitas."
    }));
}

// ───────────────────────────── Dibujos ─────────────────────────────

const INK: Color32 = Color32::from_rgb(0x1a, 0x1a, 0x1a);
const GREY: Color32 = Color32::from_rgb(0x77, 0x77, 0x77);
const PANEL: Color32 = Color32::from_rgb(0xf3, 0xf3, 0xf3);
const LINE: Color32 = Color32::from_rgb(0xa8, 0xa8, 0xa8);
const BLUE: Color32 = Color32::from_rgb(0x43, 0x00, 0xea);

/// Lienzo de 400 unidades de ancho que se adapta al hueco disponible.
struct Mock {
    p: Painter,
    o: Pos2,
    s: f32,
}

impl Mock {
    fn new(ui: &mut Ui, h: f32) -> Self {
        let s = ui.available_width().min(560.0) / 400.0;
        let (r, _) = ui.allocate_exact_size(vec2(400.0, h) * s, Sense::hover());
        Self { p: ui.painter().with_clip_rect(r.expand(12.0 * s)), o: r.min, s }
    }

    /// Ventana de navegador con la dirección arriba.
    fn browser(ui: &mut Ui, h: f32, url: &str) -> Self {
        let m = Self::new(ui, h);
        m.rect(0.0, 0.0, 400.0, h, 8.0, Color32::WHITE);
        m.rect(0.0, 0.0, 400.0, 30.0, 8.0, Color32::from_rgb(0xdd, 0xdd, 0xdd));
        m.rect(0.0, 20.0, 400.0, 10.0, 0.0, Color32::from_rgb(0xdd, 0xdd, 0xdd));
        for (i, c) in [0xff5f57_u32, 0xfebc2e, 0x28c840].into_iter().enumerate() {
            let c = Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
            m.p.circle_filled(m.at(14.0 + i as f32 * 13.0, 15.0), 4.0 * m.s, c);
        }
        m.rect(60.0, 6.0, 326.0, 18.0, 9.0, Color32::WHITE);
        m.text(70.0, 15.0, url, 9.5, GREY);
        m
    }

    fn at(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.o.x + x * self.s, self.o.y + y * self.s)
    }
    fn r(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.at(x, y), vec2(w, h) * self.s)
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, radius: f32, c: Color32) {
        self.p.rect_filled(self.r(x, y, w, h), radius * self.s, c);
    }
    fn text(&self, x: f32, y: f32, t: &str, size: f32, c: Color32) {
        self.p.text(self.at(x, y), Align2::LEFT_CENTER, t, FontId::proportional(size * self.s), c);
    }
    fn bold(&self, x: f32, y: f32, t: &str, size: f32, c: Color32) {
        self.p.text(self.at(x, y), Align2::LEFT_CENTER, t, FontId::new(size * self.s, FontFamily::Name("bold".into())), c);
    }
    fn button(&self, x: f32, y: f32, w: f32, t: &str, fill: Color32) {
        self.rect(x, y, w, 26.0, 13.0, fill);
        let f = FontId::new(11.0 * self.s, FontFamily::Name("bold".into()));
        self.p.text(self.r(x, y, w, 26.0).center(), Align2::CENTER_CENTER, t, f, Color32::WHITE);
    }
    fn field(&self, x: f32, y: f32, w: f32, t: &str) {
        let r = self.r(x, y, w, 24.0);
        self.p.rect(r, 3.0 * self.s, Color32::WHITE, Stroke::new(1.0_f32, LINE), egui::StrokeKind::Inside);
        self.text(x + 9.0, y + 12.0, t, 10.5, INK);
    }
    fn check(&self, x: f32, y: f32, on: bool, t: &str) {
        let r = self.r(x, y - 5.5, 11.0, 11.0);
        if on {
            self.p.rect_filled(r, 2.0 * self.s, BLUE);
            let st = Stroke::new(1.6 * self.s, Color32::WHITE);
            self.p.line_segment([self.at(x + 2.5, y), self.at(x + 4.8, y + 2.5)], st);
            self.p.line_segment([self.at(x + 4.8, y + 2.5), self.at(x + 8.7, y - 2.5)], st);
        } else {
            self.p.rect_stroke(r, 2.0 * self.s, Stroke::new(1.0_f32, LINE), egui::StrokeKind::Inside);
        }
        self.text(x + 17.0, y, t, 10.0, INK);
    }
    /// Marco de "aquí" con su número.
    fn mark(&self, x: f32, y: f32, w: f32, h: f32, n: usize) {
        let r = self.r(x, y, w, h);
        self.p.rect_stroke(r, 6.0 * self.s, Stroke::new(2.5 * self.s, th().accent), egui::StrokeKind::Outside);
        number(&self.p, r.right_top(), 10.0 * self.s, n);
    }
}

fn mock_dashboard(ui: &mut Ui) {
    let m = Mock::browser(ui, 250.0, "developer.spotify.com/dashboard");
    m.mark(62.0, 7.0, 322.0, 16.0, 1);
    m.bold(20.0, 62.0, "Dashboard", 20.0, INK);
    m.button(280.0, 49.0, 96.0, "Create app", BLUE);
    m.mark(276.0, 45.0, 104.0, 34.0, 4);
    m.rect(20.0, 98.0, 360.0, 128.0, 6.0, PANEL);
    m.text(118.0, 162.0, "Aquí aparecerán tus apps", 12.0, GREY);
}

fn mock_form(ui: &mut Ui) {
    let m = Mock::browser(ui, 400.0, "developer.spotify.com/dashboard/create");
    m.bold(20.0, 52.0, "Create app", 18.0, INK);
    for (y, label, value, n) in [
        (72.0, "App name *", "MicroMusic", 1),
        (126.0, "App description *", DESCRIPTION, 2),
        (180.0, "Website", "", 0),
        (234.0, "Redirect URI *", REDIRECT_URI, 3),
    ] {
        m.rect(16.0, y, 368.0, 48.0, 5.0, PANEL);
        m.bold(26.0, y + 11.0, label, 9.5, INK);
        m.field(26.0, y + 19.0, 348.0, value);
        if n > 0 {
            m.mark(26.0, y + 19.0, 348.0, 24.0, n);
        }
    }
    m.rect(16.0, 288.0, 368.0, 38.0, 5.0, PANEL);
    m.check(26.0, 307.0, true, "Web API");
    m.mark(20.0, 295.0, 78.0, 24.0, 4);
    m.check(130.0, 307.0, false, "Web Playback SDK");
    m.check(260.0, 307.0, false, "Android");
    m.check(20.0, 344.0, true, "I understand and agree with Spotify's Developer Terms…");
    m.button(20.0, 362.0, 66.0, "Save", BLUE);
    m.mark(16.0, 334.0, 290.0, 57.0, 5);
}

fn mock_client_id(ui: &mut Ui) {
    let m = Mock::browser(ui, 260.0, "developer.spotify.com/dashboard/…");
    m.rect(20.0, 44.0, 26.0, 26.0, 6.0, Color32::from_rgb(0x7a, 0x3b, 0x2a));
    m.bold(28.0, 57.0, "M", 13.0, Color32::WHITE);
    m.bold(56.0, 57.0, "MicroMusic", 17.0, INK);
    m.rect(20.0, 86.0, 360.0, 150.0, 6.0, PANEL);
    m.bold(34.0, 104.0, "Client ID", 11.0, INK);
    m.field(34.0, 114.0, 330.0, "0a1b2c3d4e5f60718293a4b5c6d7e8f9");
    m.mark(34.0, 114.0, 330.0, 24.0, 1);
    m.bold(34.0, 162.0, "Client secret", 11.0, GREY);
    m.text(34.0, 180.0, "View client secret", 11.0, BLUE);
    m.text(34.0, 212.0, "Esto de aquí no lo toques", 10.5, GREY);
}

fn mock_consent(ui: &mut Ui) {
    let m = Mock::browser(ui, 280.0, "accounts.spotify.com");
    m.rect(0.0, 30.0, 400.0, 250.0, 8.0, Color32::from_rgb(0x12, 0x12, 0x12));
    m.rect(0.0, 30.0, 400.0, 12.0, 0.0, Color32::from_rgb(0x12, 0x12, 0x12));
    m.bold(70.0, 70.0, "Permitir que MicroMusic se conecte", 14.5, Color32::WHITE);
    for (i, t) in ["Ver los datos de tu cuenta", "Ver tu actividad en Spotify", "Controlar la reproducción"].iter().enumerate() {
        let y = 104.0 + i as f32 * 24.0;
        m.p.circle_filled(m.at(84.0, y), 3.0 * m.s, GREY);
        m.text(96.0, y, t, 11.5, Color32::from_rgb(0xc8, 0xc8, 0xc8));
    }
    m.rect(120.0, 190.0, 160.0, 32.0, 16.0, Color32::from_rgb(0x1e, 0xd7, 0x60));
    m.bold(172.0, 206.0, "Aceptar", 13.0, INK);
    m.mark(116.0, 186.0, 168.0, 40.0, 2);
    m.text(175.0, 246.0, "Cancelar", 11.5, GREY);
}

fn mock_key(ui: &mut Ui) {
    let m = Mock::browser(ui, 240.0, "developer.spotify.com/dashboard/soloist");
    m.mark(62.0, 7.0, 322.0, 16.0, 1);
    m.bold(20.0, 60.0, "Spotify Soloist API Key", 17.0, INK);
    m.rect(20.0, 82.0, 360.0, 134.0, 6.0, PANEL);
    m.button(34.0, 98.0, 130.0, "Generate API key", BLUE);
    m.bold(34.0, 148.0, "API key", 11.0, INK);
    m.field(34.0, 158.0, 330.0, "••••••••••••••••••••••••••••••••");
    m.mark(28.0, 92.0, 342.0, 98.0, 3);
}

fn mock_phone(ui: &mut Ui, device: &str) {
    let m = Mock::new(ui, 330.0);
    let grey = Color32::from_rgb(0xb3, 0xb3, 0xb3);
    // Móvil con la canción sonando.
    for x in [20.0, 214.0] {
        m.rect(x, 0.0, 166.0, 330.0, 20.0, Color32::from_rgb(0x3a, 0x3a, 0x3a));
        m.rect(x + 5.0, 5.0, 156.0, 320.0, 16.0, Color32::from_rgb(0x12, 0x12, 0x12));
    }
    m.rect(45.0, 40.0, 116.0, 116.0, 6.0, Color32::from_rgb(0x4a, 0x4a, 0x5a));
    m.p.text(m.at(103.0, 98.0), Align2::CENTER_CENTER, '\u{E8D6}', FontId::new(38.0 * m.s, FontFamily::Name("icons".into())), grey);
    m.bold(45.0, 178.0, "Tu canción", 13.0, Color32::WHITE);
    m.text(45.0, 196.0, "Artista", 11.0, grey);
    m.rect(45.0, 216.0, 116.0, 3.0, 1.5, Color32::from_rgb(0x55, 0x55, 0x55));
    m.rect(45.0, 216.0, 44.0, 3.0, 1.5, Color32::WHITE);
    m.p.circle_filled(m.at(103.0, 248.0), 16.0 * m.s, Color32::WHITE);
    let icon = |x: f32, y: f32, c: char, size: f32, col: Color32| {
        m.p.text(m.at(x, y), Align2::CENTER_CENTER, c, FontId::new(size * m.s, FontFamily::Name("icons".into())), col);
    };
    icon(104.0, 248.0, '\u{E768}', 13.0, INK);
    icon(56.0, 292.0, '\u{E772}', 17.0, Color32::from_rgb(0x1e, 0xd7, 0x60));
    m.mark(43.0, 279.0, 26.0, 26.0, 2);
    // Lista de dispositivos.
    m.bold(232.0, 40.0, "Dispositivos", 14.0, Color32::WHITE);
    icon(240.0, 78.0, '\u{E8EA}', 15.0, grey);
    m.text(256.0, 78.0, "Este móvil", 12.0, Color32::WHITE);
    icon(240.0, 118.0, '\u{E767}', 15.0, Color32::from_rgb(0x1e, 0xd7, 0x60));
    let short: String = device.chars().take(16).collect();
    m.bold(256.0, 118.0, &short, 12.0, Color32::WHITE);
    m.mark(226.0, 103.0, 142.0, 30.0, 3);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f9";

    #[test]
    fn client_id_se_comprueba() {
        assert!(check_client_id(ID).is_ok());
        assert!(check_client_id(&format!("  {ID}\n")).is_ok());
        for bad in ["", "MicroMusic", REDIRECT_URI, &ID[1..], &format!("{ID}0"), &format!("Client ID {ID}")] {
            assert!(check_client_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn clave_se_comprueba() {
        assert!(check_key("abcd-1234_efgh.5678-ijkl", ID).is_ok());
        for bad in ["", ID, "corta", SOLOIST, "con espacios en medio de la clave"] {
            assert!(check_key(bad, ID).is_err(), "{bad}");
        }
    }
}
