//! Barra lateral: un panel de cristal con el menú, tu biblioteca y tu cuenta. Se puede
//! encoger hasta dejar solo los iconos.

use crate::app::{fold, Dialog, LibFilter, LibItem, MicroMusicApp, View};
use crate::settings::name_of;
use crate::skeleton;
use crate::marks;
use crate::themes::{mix, th, GLOW};
use crate::views::{popup, 
    bold, chip_sized, cover, cover_play, drag_label, ic, icon_at, icon_button, icon_font, link_menu, logo, muted, nav, new_playlist, reveal, text, text_bold,
    Action, Actions, DragPlaylist, DragTrack,
};
use egui::{pos2, vec2, Align, Align2, Color32, CursorIcon, Layout, Rect, Response, ScrollArea, Sense, Stroke, Ui, UiBuilder, Vec2};

/// Ancho con solo iconos.
const SMALL: f32 = 86.0;
const RADIUS: f32 = 14.0;

/// Lo que tarda en encogerse o agrandarse.
const FOLDING: f32 = 0.30;

/// Cómo está la barra: `t` va de 0 (entera) a 1 (solo iconos), y todo se coloca según eso.
#[derive(Clone, Copy)]
struct Fold {
    t: f32,
    /// Ancho del contenido con la barra entera: los textos no se recortan al encoger, se tapan.
    wide: f32,
}

impl Fold {
    fn at(self, wide: f32, small: f32) -> f32 {
        egui::lerp(wide..=small, self.t)
    }
    /// Lo que está a `x` del borde se acerca a donde quedará el centro con solo iconos.
    fn to_center(self, x: f32) -> f32 {
        self.at(x, (SMALL - 12.0) / 2.0 - 8.0)
    }
    /// Solo iconos, ya quieta.
    fn small(self) -> bool {
        self.t >= 1.0
    }
    /// Los textos se van en la primera mitad y vuelven en la última.
    fn words(self) -> f32 {
        (1.0 - self.t * 1.8).clamp(0.0, 1.0)
    }
    fn ink(self, color: Color32) -> Color32 {
        color.gamma_multiply(self.words())
    }
}

pub fn sidebar(app: &mut MicroMusicApp, ctx: &egui::Context, actions: &mut Actions) {
    let t = ctx.animate_bool_with_time_and_easing(egui::Id::new("nav-fold"), app.config.nav_small, FOLDING, egui::emath::easing::cubic_in_out);
    // Ancho elegido por el usuario y si en el fotograma anterior ya estaba entera.
    let id = egui::Id::new("nav-wide");
    let (wide, was_open) = ctx.data(|d| d.get_temp::<(f32, bool)>(id)).unwrap_or((284.0, false));
    let open = t <= 0.0;
    let panel = egui::SidePanel::left("sidebar").resizable(open);
    let panel = if open && was_open { panel.default_width(wide).width_range(230.0..=400.0) } else { panel.exact_width(egui::lerp(wide..=SMALL, t)) };
    let shown = panel.show_separator_line(false).frame(egui::Frame::default().fill(th().bg)).show(ctx, |ui| {
        let full = ui.max_rect();
        ui.allocate_rect(full, Sense::hover());
        let card = Rect::from_min_max(full.min + vec2(10.0, 10.0), full.max - vec2(2.0, 8.0));
        glass(ui, card);
        // Quieta, el contenido mide lo que mide; en marcha, lo que medirá al abrirse.
        let fold = Fold { t, wide: if open { card.width() - 20.0 } else { wide - 32.0 } };
        ui.set_clip_rect(card.intersect(ui.clip_rect()));
        let inner = card.shrink2(vec2(fold.at(10.0, 8.0), 10.0));
        let foot = fold.at(46.0, 84.0);
        let (body, foot) = inner.split_top_bottom_at_y(inner.bottom() - foot);
        ui.allocate_new_ui(UiBuilder::new().max_rect(foot), |ui| account(app, ui, fold, actions));
        ui.allocate_new_ui(UiBuilder::new().max_rect(body), |ui| {
            let mut content = |ui: &mut Ui| {
                menu(app, ui, fold, actions);
                library(app, ui, fold, actions);
            };
            // En una ventana baja no cabe todo: se desplaza entero y la biblioteca no desaparece.
            let least = fold.at(440.0, 460.0);
            if body.height() >= least {
                content(ui);
            } else {
                ScrollArea::vertical().id_salt("nav").drag_to_scroll(false).show(ui, |ui| {
                    ui.allocate_ui(vec2(ui.available_width(), least), content);
                });
            }
        });
    });
    let wide = if open { shown.response.rect.width() } else { wide };
    ctx.data_mut(|d| d.insert_temp(id, (wide, open)));
}

/// Fondo del panel: luz del color de acento en diagonal, borde fino y esquinas redondas.
fn glass(ui: &Ui, rect: Rect) {
    let t = th();
    let id = egui::Id::new("glass");
    let key = (t.sidebar, t.accent);
    let texture = match ui.data(|d| d.get_temp::<((Color32, Color32), egui::TextureHandle)>(id)) {
        Some((k, tex)) if k == key => tex,
        _ => {
            let (w, h) = (128, 256);
            let mut img = egui::ColorImage::new([w, h], t.sidebar);
            let mut seed = 7u32;
            for (i, p) in img.pixels.iter_mut().enumerate() {
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                // Un poco de grano: sin él, un degradado tan suave se ve a franjas.
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let grain = (seed >> 24) as f32 / 255.0 - 0.5;
                *p = mix(t.sidebar, t.accent, (glow(x, y) * GLOW + grain * 0.012).clamp(0.0, GLOW));
            }
            let tex = ui.ctx().load_texture("glass", img, egui::TextureOptions::LINEAR);
            ui.data_mut(|d| d.insert_temp(id, (key, tex.clone())));
            tex
        }
    };
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().add(egui::epaint::RectShape::filled(rect, RADIUS, Color32::WHITE).with_texture(texture.id(), uv));
    ui.painter().rect_stroke(rect, RADIUS, Stroke::new(1.0_f32, t.accent.gamma_multiply(0.45)), egui::StrokeKind::Inside);
}

/// Cuánta luz llega a cada punto (0 a 1): un foco arriba a la derecha y otro abajo.
fn glow(x: f32, y: f32) -> f32 {
    let spot = |cx: f32, cy: f32, rx: f32, ry: f32| {
        let d = ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2);
        (-d * 1.6).exp()
    };
    // El primero va inclinado, como un rayo que entra por la esquina.
    let slant = x + (0.5 - y) * 0.9;
    let ray = (-((slant - 1.35) / 0.42).powi(2)).exp();
    ray.max(spot(0.55, 1.05, 0.9, 0.38) * 0.75).min(1.0)
}

/// Línea que se desvanece por los lados.
fn fade_line(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 13.0), Sense::hover());
    let (y, on) = (r.center().y, th().text.gamma_multiply(0.28));
    let mut mesh = egui::Mesh::default();
    for (x, c) in [(r.left(), Color32::TRANSPARENT), (r.center().x, on), (r.right(), Color32::TRANSPARENT)] {
        mesh.colored_vertex(pos2(x, y), c);
        mesh.colored_vertex(pos2(x, y + 1.0), c);
    }
    for i in [0, 2] {
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
    }
    ui.painter().add(mesh);
}

/// Opción de un menú vertical, también en Ajustes.
pub fn item(ui: &mut Ui, icon: char, label: &str, selected: bool) -> Response {
    let wide = ui.available_width();
    folding_item(ui, icon, label, selected, 0.0, Fold { t: 0.0, wide })
}

/// `taken`: lo que ocupa otra cosa a la derecha.
fn folding_item(ui: &mut Ui, icon: char, label: &str, selected: bool, taken: f32, fold: Fold) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), fold.at(34.0, 40.0)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label));
    if selected || resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, 8.0, th().text.gamma_multiply(if selected { 0.09 } else { 0.05 }));
    }
    let color = if selected { th().text } else { th().muted };
    let x = rect.left() + fold.to_center(20.0);
    // De medio en medio punto: cada tamaño distinto ocupa memoria.
    let size = (fold.at(16.0, 18.0) * 2.0).round() / 2.0;
    ui.painter().text(pos2(x, rect.center().y), Align2::CENTER_CENTER, icon, icon_font(size), color);
    if fold.small() {
        return resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label);
    }
    text(ui, pos2(x + 20.0, rect.center().y - 10.0), label, 14.0, fold.ink(color), fold.wide - 62.0 - taken);
    if selected {
        ui.painter().text(pos2(rect.right() - 14.0, rect.center().y), Align2::CENTER_CENTER, ic::CHEVRON, icon_font(10.0), fold.ink(color));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// La marca luminosa de la pantalla actual, sobre el borde del panel.
fn marker(ui: &Ui, y: f32, edge: f32) {
    let bar = Rect::from_center_size(pos2(edge, y), vec2(4.0, 20.0));
    if !ui.clip_rect().y_range().contains(y) {
        return;
    }
    let paint = ui.ctx().layer_painter(ui.layer_id());
    for (grow, light) in [(7.0, 0.07), (4.5, 0.12), (2.5, 0.22)] {
        paint.rect_filled(bar.expand(grow), 2.0 + grow, th().accent.gamma_multiply(light));
    }
    paint.rect_filled(bar, 2.0, th().text);
}

/// Lo que baja al encoger baja primero y se acerca después: así no pasa por encima de nada.
fn ahead(t: f32) -> f32 {
    (t * 1.6).min(1.0)
}

fn menu(app: &mut MicroMusicApp, ui: &mut Ui, fold: Fold, actions: &mut Actions) {
    let small = app.config.nav_small;
    let edge = ui.max_rect().left() - fold.at(10.0, 8.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), fold.at(34.0, 70.0)), Sense::hover());
    let face = pos2(r.left() + fold.to_center(18.0), r.top() + fold.at(16.0, 15.0));
    logo(ui, Rect::from_center_size(face, Vec2::splat(fold.at(28.0, 30.0))));
    text_bold(ui, pos2(face.x + 24.0, r.top() + 3.0), "MicroMusic", 18.0, fold.ink(th().text), fold.wide - 80.0);
    let button = pos2(r.left() + fold.to_center(r.width() - 16.0), r.top() + egui::lerp(16.0..=53.0, ahead(fold.t)));
    let tip = if small { "Agrandar la barra" } else { "Encoger la barra" };
    if icon_at(ui, Rect::from_center_size(button, Vec2::splat(30.0)), ic::MENU, 14.0, th().muted, tip).clicked() {
        app.config.nav_small = !small;
        app.config.save();
        // Encogida no se ven ni el filtro ni la búsqueda: que no escondan nada.
        app.lib_filter = LibFilter::All;
        app.lib_query.clear();
        ui.data_mut(|d| d.insert_temp(filter_id(), false));
    }
    ui.add_space(4.0);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut list = vec![
            (ic::HOME, "Inicio", View::Home, ""),
            (ic::SEARCH, "Buscar", View::Search, ""),
            (ic::DJ, "Tu DJ", View::Dj, ""),
            (ic::HEART, "Canciones que te gustan", View::Liked, "spotify:"),
            if app.youtube() { (ic::CLOCK, "Historial", View::Top, "") } else { (ic::TREND, "Lo que más escuchas", View::Top, "") },
        ];
        if app.config.fused {
            // Cada servicio tiene su lista.
            list.insert(4, (ic::HEART, "Canciones que te gustan", View::Playlist("LM".into()), "youtube:"));
        }
        for (icon, label, view, of) in list {
            let on = app.view == view;
            let r = folding_item(ui, icon, label, on, marks::width(of, None), fold);
            marks::paint(ui.painter(), pos2(r.rect.right() - if on { 26.0 } else { 8.0 }, r.rect.center().y), of, None, fold.words());
            if on {
                marker(ui, r.rect.center().y, edge);
            }
            if r.clicked() {
                actions.push(Action::Nav(view));
            }
        }
    });
    fade_line(ui);
}

/// Tu nombre (abre tu perfil) y los ajustes, siempre abajo.
fn account(app: &MicroMusicApp, ui: &mut Ui, fold: Fold, actions: &mut Actions) {
    ui.spacing_mut().item_spacing.y = 0.0;
    fade_line(ui);
    let r = ui.available_rect_before_wrap();
    let small = fold.small();
    let row = r.top() + 16.5;
    let face = pos2(r.left() + fold.to_center(20.0), row);
    let gear = pos2(r.left() + fold.to_center(r.width() - 16.0), egui::lerp(row..=r.top() + 54.0, ahead(fold.t)));
    let color = if app.view == View::Settings { th().text } else { th().muted };
    if icon_at(ui, Rect::from_center_size(gear, Vec2::splat(32.0)), ic::SETTINGS, 16.0, color, "Ajustes").clicked() {
        actions.push(Action::Nav(View::Settings));
    }
    let Some(u) = &app.user else {
        let state = match () {
            _ if app.login_pending => "Acepta en el navegador…",
            _ if app.api.is_none() => "",
            _ if app.library_error.is_some() => "Sin conexión",
            _ => "Conectando…",
        };
        if !small {
            text(ui, pos2(r.left() + 6.0, row - 9.0), state, 13.0, fold.ink(th().muted), fold.wide - 50.0);
        }
        return;
    };
    let name = name_of(u);
    let hit = if small { Rect::from_center_size(face, Vec2::splat(34.0)) } else { Rect::from_min_max(r.min, pos2((gear.x - 18.0).max(face.x + 17.0), r.top() + 33.0)) };
    let resp = ui.interact(hit, ui.id().with("account"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let here = matches!(app.view, View::Profile | View::Stats);
    if here || resp.hovered() {
        ui.painter().rect_filled(hit, 8.0, th().text.gamma_multiply(if here { 0.09 } else { 0.05 }));
    }
    crate::profile::avatar(ui, face, 28.0, u);
    if !small {
        text(ui, pos2(face.x + 24.0, face.y - 9.5), name, 14.0, fold.ink(th().text), fold.wide - 84.0);
    }
    if resp.clicked() {
        actions.push(Action::Nav(View::Profile));
    }
    if small {
        resp.on_hover_text(name);
    }
}

// ── Biblioteca ──

fn filter_id() -> egui::Id {
    egui::Id::new("lib-filter")
}

pub(crate) fn lib_icon(f: LibFilter) -> char {
    match f {
        LibFilter::Artists => ic::PERSON,
        LibFilter::Shows => ic::MIC,
        _ => ic::NOTE,
    }
}

/// Los cuatro filtros caben en una línea con el ancho normal de la barra.
fn chips(app: &mut MicroMusicApp, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        ui.spacing_mut().button_padding = vec2(6.5, 3.0);
        for (label, f) in [("Playlists", LibFilter::Playlists), ("Álbumes", LibFilter::Albums), ("Artistas", LibFilter::Artists), ("Podcasts", LibFilter::Shows)] {
            // Con YouTube Music la app no lleva podcasts.
            if f == LibFilter::Shows && app.youtube() {
                continue;
            }
            let on = app.lib_filter == f;
            if chip_sized(ui, label, on, 12.0).clicked() {
                app.lib_filter = if on { LibFilter::All } else { f };
            }
        }
    });
}

/// Lo que sale en la lista: carpetas, y playlists dentro o fuera de ellas.
enum Entry<'a> {
    Folder { at: usize, holds: Vec<&'a LibItem> },
    Item { it: &'a LibItem, inside: bool },
}

/// Las carpetas van delante. Al buscar no se usan: importa encontrar, no dónde está.
fn entries(app: &MicroMusicApp) -> Vec<Entry<'_>> {
    let plain = |it| Entry::Item { it, inside: false };
    let folders = &app.config.folders;
    if folders.is_empty() || !app.lib_query.is_empty() || !matches!(app.lib_filter, LibFilter::All | LibFilter::Playlists) {
        return items(app).into_iter().map(plain).collect();
    }
    let mut out = Vec::new();
    for (at, f) in folders.iter().enumerate() {
        let holds: Vec<&LibItem> = f.items.iter().filter_map(|u| app.library.iter().find(|i| i.uri == *u)).collect();
        out.push(Entry::Folder { at, holds: holds.clone() });
        if f.open {
            out.extend(holds.into_iter().map(|it| Entry::Item { it, inside: true }));
        }
    }
    out.extend(items(app).into_iter().filter(|i| !folders.iter().any(|f| f.items.contains(&i.uri))).map(plain));
    out
}

pub(crate) fn items(app: &MicroMusicApp) -> Vec<&LibItem> {
    let q = fold(app.lib_query.trim());
    app.library
        .iter()
        .filter(|i| app.lib_filter == LibFilter::All || i.filter == app.lib_filter)
        .filter(|i| q.is_empty() || fold(&i.title).contains(&q) || fold(&i.subtitle).contains(&q))
        .collect()
}

/// Título, buscador, «+» y filtros. No existe con la barra encogida.
fn library_head(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let mut filtering = ui.data(|d| d.get_temp::<bool>(filter_id())).unwrap_or(false);
    let mut focus = false;
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
        ui.add_space(4.0);
        let label = ui.add(egui::Label::new(bold("Tu biblioteca", 15.0)).sense(Sense::click()));
        if label.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Ver en cuadrícula").clicked() {
            actions.push(Action::Nav(View::Library));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if app.api.is_none() {
                return;
            }
            ui.spacing_mut().item_spacing.x = 0.0;
            let add = icon_button(ui, ic::ADD, 14.0, th().muted, "Crear");
            let id = ui.id().with("add-menu");
            if add.clicked() {
                ui.memory_mut(|m| m.toggle_popup(id));
            }
            popup(ui, id, &add, add.rect.center().x, false, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                ui.set_min_width(150.0);
                ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                ui.with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
                    if ui.button("Nueva playlist").clicked() {
                        actions.push(new_playlist());
                    }
                    if ui.button("Nueva carpeta").clicked() {
                        actions.push(new_folder(None));
                    }
                });
            });
            let color = if filtering { th().accent } else { th().muted };
            if icon_button(ui, ic::SEARCH, 13.0, color, "Buscar en tu biblioteca").clicked() {
                filtering = !filtering;
                focus = filtering;
                app.lib_query.clear();
                ui.data_mut(|d| d.insert_temp(filter_id(), filtering));
            }
        });
    });
    if app.api.is_none() {
        return;
    }
    chips(app, ui);
    if filtering {
        let edit = ui.add(egui::TextEdit::singleline(&mut app.lib_query).hint_text("Buscar en tu biblioteca").desired_width(f32::INFINITY).margin(vec2(8.0, 5.0)));
        if focus {
            edit.request_focus();
        }
    }
    if app.lib_filter == LibFilter::Shows && app.lib_query.is_empty() && item(ui, ic::MIC, "Tus episodios", app.view == View::Episodes).clicked() {
        actions.push(Action::Nav(View::Episodes));
    }
}

/// La cabecera se pliega hacia arriba, sin recolocar lo que tiene dentro.
fn folding_head(app: &mut MicroMusicApp, ui: &mut Ui, fold: Fold, actions: &mut Actions) {
    let id = egui::Id::new("lib-head");
    let height = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(66.0);
    let at = ui.cursor().min;
    let mut inside = ui.new_child(UiBuilder::new().id_salt("lib-head").max_rect(Rect::from_min_size(at, vec2(fold.wide, ui.available_height()))));
    if fold.t > 0.0 {
        let seen = Rect::from_min_size(at, vec2(ui.available_width(), height * (1.0 - fold.t)));
        inside.set_clip_rect(seen.intersect(ui.clip_rect()));
        inside.multiply_opacity(fold.words());
    }
    library_head(app, &mut inside, actions);
    let real = inside.min_rect().height();
    ui.data_mut(|d| d.insert_temp(id, real));
    ui.allocate_space(vec2(ui.available_width(), real * (1.0 - fold.t)));
}

fn library(app: &mut MicroMusicApp, ui: &mut Ui, fold: Fold, actions: &mut Actions) {
    let small = fold.small();
    if !small {
        folding_head(app, ui, fold, actions);
    }
    if app.api.is_none() {
        return;
    }
    let area = ui.available_rect_before_wrap();
    if !app.library_loaded {
        reveal(ui, "sidebar", area, false, th().sidebar);
        match &app.library_error {
            None => skeleton::sidebar(ui),
            // En la propia pantalla de biblioteca ya sale el error grande.
            Some(_) if app.view == View::Library => {}
            Some(_) if small => {
                if icon_button(ui, ic::RELOAD, 15.0, th().muted, "No se pudo cargar tu biblioteca. Recargar").clicked() {
                    actions.push(Action::Reload);
                }
            }
            Some(_) => {
                ui.add_space(6.0);
                ui.label(muted("No se pudo cargar tu biblioteca."));
                if ui.button("Recargar").clicked() {
                    actions.push(Action::Reload);
                }
            }
        }
        return;
    }
    let list = entries(app);
    if list.is_empty() && !app.lib_query.is_empty() {
        ui.label(muted("Sin resultados."));
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    ScrollArea::vertical().auto_shrink([false, false]).drag_to_scroll(false).show_rows(ui, 52.0, list.len(), |ui, range| {
        for e in &list[range] {
            match e {
                Entry::Folder { at, holds } => folder_row(app, ui, *at, holds, fold, actions),
                Entry::Item { it, inside } => library_row(app, ui, it, *inside, fold, actions),
            }
        }
    });
    reveal(ui, "sidebar", area, true, th().sidebar);
}

fn new_folder(add: Option<String>) -> Action {
    Action::Dialog(Dialog::Folder { at: None, name: String::new(), add })
}

/// Una carpeta: pulsarla la abre o la cierra, y se le pueden soltar playlists encima.
fn folder_row(app: &MicroMusicApp, ui: &mut Ui, at: usize, holds: &[&LibItem], fold: Fold, actions: &mut Actions) {
    let f = &app.config.folders[at];
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, f.open, &f.name));
    if resp.dnd_hover_payload::<DragPlaylist>().is_some() {
        ui.painter().rect_stroke(rect.shrink(1.0), 6.0, Stroke::new(2.0_f32, th().accent), egui::StrokeKind::Inside);
    }
    if let Some(d) = resp.dnd_release_payload::<DragPlaylist>() {
        actions.push(Action::MoveToFolder(d.0.clone(), Some(at)));
    }
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, 8.0, th().text.gamma_multiply(0.05));
    }
    let x = rect.left() + fold.to_center(26.0);
    let img = Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(40.0));
    // Cerrada, avisa de que lo que suena está dentro.
    let playing = !f.open && holds.iter().any(|i| i.uri == app.now.context_uri);
    let color = if playing { th().playing } else { th().text };
    ui.painter().rect_filled(img, 4.0, th().selected);
    ui.painter().text(img.center(), Align2::CENTER_CENTER, ic::FOLDER, icon_font(17.0), color);
    if fold.words() > 0.0 {
        let w = fold.wide - 90.0;
        text(ui, pos2(x + 30.0, rect.top() + 8.0), &f.name, 14.0, fold.ink(color), w);
        let count = if holds.len() == 1 { "1 playlist".to_owned() } else { format!("{} playlists", holds.len()) };
        text(ui, pos2(x + 30.0, rect.top() + 28.0), &count, 12.0, fold.ink(th().muted), w);
        let arrow = if f.open { ic::CHEVRON_DOWN } else { ic::CHEVRON };
        ui.painter().text(pos2(rect.right() - 14.0, rect.center().y), Align2::CENTER_CENTER, arrow, icon_font(10.0), fold.ink(th().muted));
    }
    if resp.clicked() {
        actions.push(Action::ToggleFolder(at));
    }
    let resp = if fold.small() { resp.on_hover_text(&f.name) } else { resp };
    resp.on_hover_cursor(CursorIcon::PointingHand).context_menu(|ui| {
        if ui.button("Cambiar nombre…").clicked() {
            actions.push(Action::Dialog(Dialog::Folder { at: Some(at), name: f.name.clone(), add: None }));
            ui.close_menu();
        }
        if ui.button("Quitar carpeta").on_hover_text("Las playlists no se borran").clicked() {
            actions.push(Action::RemoveFolder(at));
            ui.close_menu();
        }
    });
}

/// Elegir carpeta para una playlist.
fn folder_menu(app: &MicroMusicApp, ui: &mut Ui, uri: &str, actions: &mut Actions) {
    let folders = &app.config.folders;
    let current = folders.iter().position(|f| f.items.iter().any(|u| u == uri));
    ui.menu_button("Mover a una carpeta", |ui| {
        ui.set_min_width(170.0);
        if ui.button("Nueva carpeta…").clicked() {
            actions.push(new_folder(Some(uri.to_owned())));
            ui.close_menu();
        }
        for (i, f) in folders.iter().enumerate().filter(|(i, _)| Some(*i) != current) {
            if ui.button(&f.name).clicked() {
                actions.push(Action::MoveToFolder(uri.to_owned(), Some(i)));
                ui.close_menu();
            }
        }
    });
    if current.is_some() && ui.button("Sacar de la carpeta").clicked() {
        actions.push(Action::MoveToFolder(uri.to_owned(), None));
        ui.close_menu();
    }
}

fn library_row(app: &MicroMusicApp, ui: &mut Ui, it: &LibItem, inside: bool, fold: Fold, actions: &mut Actions) {
    let small = fold.small();
    let playlist = it.filter == LibFilter::Playlists;
    let sense = if playlist { Sense::click_and_drag() } else { Sense::click() };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), sense);
    if playlist {
        resp.dnd_set_drag_payload(DragPlaylist(it.uri.clone()));
        drag_label(ui, &resp, &it.title);
    }
    let selected = View::from_uri(&it.uri).is_some_and(|v| v == app.view);
    let playing = !it.uri.is_empty() && it.uri == app.now.context_uri;
    if let Some(id) = &it.editable_id {
        if resp.dnd_hover_payload::<DragTrack>().is_some() {
            ui.painter().rect_stroke(rect.shrink(1.0), 6.0, Stroke::new(2.0_f32, th().accent), egui::StrokeKind::Inside);
        }
        if let Some(d) = resp.dnd_release_payload::<DragTrack>() {
            actions.push(Action::AddTo { id: id.clone(), name: it.title.clone(), uri: d.uri.clone() });
        }
    }
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, th().text.gamma_multiply(if selected { 0.09 } else { 0.05 }));
    }
    let indent = if inside { 14.0 } else { 0.0 };
    let x = rect.left() + fold.to_center(26.0 + indent);
    let img = Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(if inside { 36.0 } else { 40.0 }));
    cover(ui, img, it.image.as_deref(), if it.filter == LibFilter::Artists { 20.0 } else { 4.0 }, lib_icon(it.filter));
    // Encogida, la portada es lo único que se ve: pulsarla abre, como en el resto.
    let over_play = !small && ui.rect_contains_pointer(rect) && it.filter != LibFilter::Shows && cover_play(ui, img, app, &it.uri, actions);
    if playing && fold.t > 0.0 {
        ui.painter().rect_stroke(img.expand(2.0), 6.0, Stroke::new(2.0_f32, th().playing.gamma_multiply(fold.t)), egui::StrokeKind::Outside);
    }
    if fold.words() > 0.0 {
        let w = fold.wide - 66.0 - indent - marks::width(&it.uri, None);
        marks::paint(ui.painter(), pos2(rect.right() - 8.0, rect.center().y), &it.uri, None, fold.words());
        text(ui, pos2(x + 30.0, rect.top() + 8.0), &it.title, 14.0, fold.ink(if playing { th().playing } else { th().text }), w);
        text(ui, pos2(x + 30.0, rect.top() + 28.0), &it.subtitle, 12.0, fold.ink(th().muted), w);
    }
    if over_play {
        // El clic era para el botón.
    } else if resp.double_clicked() && it.filter != LibFilter::Shows {
        actions.push(Action::PlayContext(it.uri.clone(), false));
    } else if resp.clicked() {
        actions.extend(nav(&it.uri));
    }
    let resp = if small { resp.on_hover_text(&it.title) } else { resp };
    resp.on_hover_cursor(CursorIcon::PointingHand).context_menu(|ui| {
        if it.filter != LibFilter::Shows {
            for (label, shuffle) in [("Reproducir", false), ("Reproducir en aleatorio", true)] {
                if ui.button(label).clicked() {
                    actions.push(Action::PlayContext(it.uri.clone(), shuffle));
                    ui.close_menu();
                }
            }
        }
        if playlist {
            folder_menu(app, ui, &it.uri, actions);
        }
        link_menu(ui, &it.uri, actions);
        ui.separator();
        let own = it.filter == LibFilter::Playlists && it.editable_id.is_some();
        if ui.button(if own { "Eliminar playlist…" } else { "Quitar de tu biblioteca" }).clicked() {
            actions.push(if own {
                Action::Dialog(Dialog::DeletePlaylist { uri: it.uri.clone(), name: it.title.clone() })
            } else {
                Action::Save(it.uri.clone(), false)
            });
            ui.close_menu();
        }
    });
}
