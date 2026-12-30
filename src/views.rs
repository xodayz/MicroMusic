//! Todo el dibujo de la interfaz con egui.
//!
//! Patrón usado: mientras se dibuja, los clics no modifican el estado directamente;
//! se apuntan como `Action` en una lista y se aplican al final del frame. Así evitamos
//! pelearnos con el "borrow checker" (no podemos leer `app.content` y a la vez
//! llamar a `app.play(...)`, que necesita `&mut app`).

use crate::api::{self, AlbumRef, Artist, Playlist, Show, Track};
use crate::app::{
    Content, Ctl, Dialog, LibFilter, ListKind, MicroMusicApp, PlayReq, PlaylistForm, Repeat, SearchTab, Sleep, Sort, Update, View,
};
use crate::skeleton;
use crate::vinyl;
use crate::config::Service;
use crate::fusion::owner;
use crate::jam::{Jam, Mine};
use crate::marks;
use crate::themes::{self, th, DANGER};
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    pos2, vec2, Align, Align2, Color32, CursorIcon, FontFamily, FontId, Key, Layout, Modifiers, Pos2, Rect, Response,
    RichText, ScrollArea, Sense, Stroke, TextFormat, Ui, UiBuilder, Vec2,
};
use serde_json::json;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

// ── Paleta (derivada del logo) ──

/// Glifos de la fuente de iconos de Windows (Segoe Fluent Icons / MDL2 Assets).
pub(crate) mod ic {
    pub const PLAY: char = '\u{E768}';
    pub const PAUSE: char = '\u{E769}';
    pub const NEXT: char = '\u{E893}';
    pub const PREV: char = '\u{E892}';
    pub const SHUFFLE: char = '\u{E8B1}';
    pub const REPEAT: char = '\u{E8EE}';
    pub const REPEAT_ONE: char = '\u{E8ED}';
    pub const VOLUME: char = '\u{E767}';
    pub const VOLUME_LOW: char = '\u{E993}';
    pub const MUTE: char = '\u{E74F}';
    pub const HEART: char = '\u{EB51}';
    pub const HEART_FILL: char = '\u{EB52}';
    pub const SEARCH: char = '\u{E721}';
    pub const HOME: char = '\u{E80F}';
    pub const SETTINGS: char = '\u{E713}';
    pub const BACK: char = '\u{E72B}';
    pub const FORWARD: char = '\u{E72A}';
    pub const ADD: char = '\u{E710}';
    pub const DEVICES: char = '\u{E772}';
    pub const MORE: char = '\u{E712}';
    pub const QUEUE: char = '\u{E8FD}';
    pub const NOTE: char = '\u{E8D6}';
    pub const MIC: char = '\u{E720}';
    pub const PERSON: char = '\u{E77B}';
    pub const CLOCK: char = '\u{E917}';
    pub const CLOSE: char = '\u{E711}';
    pub const MINI: char = '\u{E73F}';
    pub const TREND: char = '\u{E9D9}';
    pub const EDIT: char = '\u{E70F}';
    pub const DJ: char = '\u{E7F6}';
    pub const PICTURE: char = '\u{EB9F}';
    pub const MENU: char = '\u{E700}';
    pub const CHEVRON: char = '\u{E76C}';
    pub const RELOAD: char = '\u{E72C}';
    pub const COLOR: char = '\u{E790}';
    pub const EQUALIZER: char = '\u{E9E9}';
    pub const SPEAKER: char = '\u{E7F5}';
    pub const LINK: char = '\u{E71B}';
    pub const KEYBOARD: char = '\u{E765}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const CHEVRON_DOWN: char = '\u{E70D}';
    pub const PEOPLE: char = '\u{E716}';
    pub const STATS: char = '\u{E9D2}';
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ListSrc {
    Content,
    Popular,
    SearchTracks,
    SearchEpisodes,
    HomeTop,
    ProfileTop,
    Dj,
}

/// Lo que se arrastra desde una fila de canción.
pub(crate) struct DragTrack {
    pub(crate) pos: usize,
    pub(crate) uri: String,
}

/// Lo que se arrastra desde una playlist de la barra lateral.
pub(crate) struct DragPlaylist(pub(crate) String);

pub(crate) enum Action {
    Nav(View),
    Back,
    Forward,
    PlayAt(ListSrc, usize),
    PlayOne(Track),
    PlayContext(String, bool),
    PlayList(bool),
    /// Empezar (o seguir) la mezcla del DJ.
    PlayDj,
    NextDjBlock,
    RemixDj,
    PickPicture(Option<std::path::PathBuf>),
    Queue(String),
    SkipTo(usize),
    Save(String, bool),
    AddTo { id: String, name: String, uri: String },
    RemoveFrom(String),
    Move(usize, usize),
    Dialog(Dialog),
    CloseDialog,
    SubmitPlaylist,
    DeletePlaylist(String),
    ToggleFolder(usize),
    MoveToFolder(String, Option<usize>),
    RemoveFolder(usize),
    SubmitFolder,
    CountStats(bool),
    ClearStats,
    Exclusive(bool),
    Service(Service),
    /// Entrar en un servicio, o salir de él.
    Link(Service),
    Unlink(Service),
    Fuse(bool),
    Prefer(Service),
    Copy(String),
    Open(String),
    Login,
    SearchTyped,
    SearchNow,
    SearchTab(SearchTab),
    SearchRecent(String),
    SearchMore,
    ClearRecent,
    TopRange(&'static str),
    Reload,
    StartSoloist,
    StopSoloist,
    UpdateSoloist,
    OpenSetup,
    CheckUpdates,
    InstallUpdate,
    ShowUpdate(bool),
    SaveSettings,
    TransferHere,
    Transfer(String, String),
    LoadDevices,
    Ctl(Ctl),
    Mute,
    ToggleQueue,
    ToggleNow,
    ToggleMini,
    SetSleep(Option<Sleep>),
    /// Entrar con ese código y apodo; sin código, crear uno.
    EnterJam(String, String),
    LeaveJam,
    /// Pasar a una canción del Jam, o quitarla.
    JamGo(u64),
    JamDrop(u64),
}

pub(crate) type Actions = Vec<Action>;

// ───────────────────────────── Tema y fuentes ─────────────────────────────

const CJK_JP: u8 = 1;
const CJK_KR: u8 = 2;
static EXTRA_FONTS: AtomicU8 = AtomicU8::new(0);

fn load_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    for (name, bytes) in [
        ("saeada", include_bytes!("../assets/fonts/LTSaeada-Regular.otf").as_slice()),
        ("saeada-bold", include_bytes!("../assets/fonts/LTSaeada-SemiBold.otf").as_slice()),
    ] {
        fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
    }
    let mut add = |name: &str, files: &[&str]| -> bool {
        let Some(bytes) = files.iter().find_map(|f| std::fs::read(dir.join(f)).ok()) else { return false };
        fonts.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
        true
    };
    let regular = add("ui", &["segoeui.ttf"]);
    let bold = add("ui-bold", &["seguisb.ttf", "segoeuib.ttf"]);
    let symbols = add("symbols", &["seguisym.ttf"]);
    let icons = add("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]);
    let extra = EXTRA_FONTS.load(Ordering::Relaxed);
    let jp = extra & CJK_JP != 0 && add("jp", &["YuGothM.ttc", "msgothic.ttc", "msyh.ttc"]);
    let kr = extra & CJK_KR != 0 && add("kr", &["malgun.ttf"]);

    let mut base = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if regular {
        base.insert(0, "ui".into()); // letras que LT Saeada no trae
    }
    base.insert(0, "saeada".into());
    for (on, name) in [(symbols, "symbols"), (jp, "jp"), (kr, "kr")] {
        if on {
            base.push(name.into());
        }
    }
    let with_first = |on: bool, name: &str| {
        let mut f = base.clone();
        if on {
            f.insert(0, name.to_owned());
        }
        f
    };
    fonts.families.insert(FontFamily::Name("bold".into()), {
        let mut f = with_first(bold, "ui-bold");
        f.insert(0, "saeada-bold".into());
        f
    });
    fonts.families.insert(FontFamily::Name("icons".into()), with_first(icons, "icons"));
    fonts.families.insert(FontFamily::Proportional, base);
    ctx.set_fonts(fonts);
}

/// Carga las fuentes japonesa/china o coreana solo cuando aparece un título que las usa
/// (ocupan más de 10 MB cada una).
pub fn need_fonts(ctx: &egui::Context, text: &str) {
    if text.is_ascii() {
        return;
    }
    let mut need = 0;
    for c in text.chars() {
        match c as u32 {
            0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF => need |= CJK_JP,
            0x1100..=0x11FF | 0xAC00..=0xD7AF => need |= CJK_KR,
            _ => {}
        }
    }
    if need & !EXTRA_FONTS.fetch_or(need, Ordering::Relaxed) != 0 {
        load_fonts(ctx);
    }
}

/// Prepara fuentes, tamaños y colores al arrancar.
pub fn apply_theme(ctx: &egui::Context, palette: &str) {
    load_fonts(ctx);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.interaction.selectable_labels = false;
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.0));
        s.text_styles.insert(egui::TextStyle::Heading, FontId::new(26.0, FontFamily::Name("bold".into())));
    });
    apply_palette(ctx, palette);
}

/// Cambia los colores de toda la app al momento.
pub fn apply_palette(ctx: &egui::Context, id: &str) {
    let t = themes::find(id).theme();
    themes::set(t);
    let mut v = if t.light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = t.bg;
    v.window_fill = t.window;
    v.window_stroke = Stroke::new(1.0_f32, t.selected);
    v.extreme_bg_color = t.field;
    v.code_bg_color = t.field;
    v.faint_bg_color = t.hover;
    v.selection.bg_fill = t.selection;
    v.selection.stroke = Stroke::new(1.0_f32, t.text);
    v.hyperlink_color = t.accent;
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.fg_stroke.color = t.text;
        w.corner_radius = egui::CornerRadius::same(6);
    }
    v.widgets.inactive.bg_fill = t.selected;
    v.widgets.inactive.weak_bg_fill = t.field;
    v.widgets.open.weak_bg_fill = t.field;
    v.widgets.hovered.weak_bg_fill = t.selected;
    v.widgets.active.weak_bg_fill = t.selected;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, t.hover);
    v.slider_trailing_fill = true;
    let (theme, bar) = if t.light { (egui::Theme::Light, egui::SystemTheme::Light) } else { (egui::Theme::Dark, egui::SystemTheme::Dark) };
    ctx.set_theme(theme);
    ctx.set_visuals_of(theme, v);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(bar)); // barra de título
    ctx.request_repaint();
}

// ───────────────────────────── Imágenes ─────────────────────────────

pub(crate) fn cover(ui: &Ui, rect: Rect, url: Option<&str>, radius: f32, fallback: char) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    painter.rect_filled(rect, radius, th().selected);
    match url.map(|u| crate::covers::get(ui.ctx(), u, rect.width())) {
        Some(Some((texture, alpha))) => {
            egui::Image::new((texture, rect.size())).corner_radius(radius as u8).tint(Color32::WHITE.gamma_multiply(alpha)).paint_at(ui, rect);
        }
        Some(None) => {} // cargando
        None => {
            painter.text(rect.center(), Align2::CENTER_CENTER, fallback, icon_font(rect.width() * 0.4), th().muted);
        }
    }
}

// ───────────────────────────── Utilidades de dibujo ─────────────────────────────

pub(crate) fn icon_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}
pub(crate) fn bold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(size, FontFamily::Name("bold".into())))
}
pub(crate) fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(th().muted)
}

fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Pinta texto en una sola línea, cortándolo con "…" si no cabe en `max_w`.
fn text_font(ui: &Ui, pos: Pos2, text: &str, font: FontId, color: Color32, max_w: f32) -> Rect {
    let size = font.size;
    let mut job = LayoutJob::single_section(
        text.replace('\n', " "),
        TextFormat { font_id: font, color, ..Default::default() },
    );
    job.wrap = TextWrapping::truncate_at_width(max_w.max(10.0));
    let galley = ui.fonts(|f| f.layout_job(job));
    // LT Saeada es más baja que otras fuentes: se centra en una línea de altura normal.
    let rect = Rect::from_min_size(pos, vec2(galley.size().x, galley.size().y.max(size * 1.33)));
    ui.painter().galley(pos + vec2(0.0, (rect.height() - galley.size().y) * 0.5), galley, color);
    rect
}
/// Una línea centrada en `top.x`.
fn text_centered(ui: &Ui, top: Pos2, s: &str, font: FontId, color: Color32, max_w: f32) {
    let mut job = LayoutJob::single_section(s.replace('\n', " "), TextFormat { font_id: font, color, ..Default::default() });
    job.wrap = TextWrapping::truncate_at_width(max_w.max(10.0));
    let galley = ui.fonts(|f| f.layout_job(job));
    ui.painter().galley(top - vec2(galley.size().x / 2.0, 0.0), galley, color);
}
pub(crate) fn text(ui: &Ui, pos: Pos2, s: &str, size: f32, color: Color32, max_w: f32) -> Rect {
    text_font(ui, pos, s, FontId::proportional(size), color, max_w)
}
pub(crate) fn text_bold(ui: &Ui, pos: Pos2, s: &str, size: f32, color: Color32, max_w: f32) -> Rect {
    text_font(ui, pos, s, FontId::new(size, FontFamily::Name("bold".into())), color, max_w)
}

/// Botón de icono sin fondo, colocado en `rect`.
pub(crate) fn icon_at(ui: &mut Ui, rect: Rect, icon: char, size: f32, color: Color32, tip: &str) -> Response {
    let resp = ui.interact(rect, ui.id().with((tip, rect.min.x as i32, rect.min.y as i32)), Sense::click());
    let color = if resp.hovered() && color == th().muted { th().text } else { color };
    if resp.hovered() {
        ui.painter().circle_filled(rect.center(), rect.width() * 0.5, th().text.gamma_multiply(0.055));
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, icon_font(size), color);
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}
pub(crate) fn icon_button(ui: &mut Ui, icon: char, size: f32, color: Color32, tip: &str) -> Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
    icon_at(ui, rect, icon, size, color, tip)
}

/// Icono que despliega un menú.
fn icon_menu(ui: &mut Ui, rect: Rect, icon: char, size: f32, color: Color32, add: impl FnOnce(&mut Ui)) -> Response {
    ui.allocate_new_ui(UiBuilder::new().max_rect(rect).layout(Layout::centered_and_justified(egui::Direction::TopDown)), |ui| {
        ui.spacing_mut().button_padding = Vec2::ZERO;
        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        ui.menu_button(RichText::new(icon).font(icon_font(size)).color(color), add).response
    })
    .inner
}

/// Icono de la barra inferior cuyo menú se abre hacia arriba, sin tapar el propio icono.
fn icon_popup(ui: &mut Ui, rect: Rect, icon: char, color: Color32, tip: &str, add: impl FnOnce(&mut Ui)) -> Response {
    icon_panel(ui, rect, icon, color, tip, egui::PopupCloseBehavior::CloseOnClick, 236.0, |ui| {
        ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        ui.with_layout(Layout::top_down_justified(Align::LEFT), add);
    })
}

/// Como `icon_popup`, eligiendo cuándo se cierra. Si mide `width`, no se pega al borde derecho.
#[allow(clippy::too_many_arguments)]
fn icon_panel(ui: &mut Ui, rect: Rect, icon: char, color: Color32, tip: &str, close: egui::PopupCloseBehavior, width: f32, add: impl FnOnce(&mut Ui)) -> Response {
    let resp = icon_at(ui, rect, icon, 15.0, color, tip);
    let id = ui.id().with(("popup", tip));
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    let mut anchor = resp.clone();
    let over = anchor.rect.left() + width - (ui.ctx().screen_rect().right() - 12.0);
    anchor.rect = anchor.rect.translate(vec2(-over.max(0.0), -4.0));
    popup(ui, id, &anchor, resp.rect.center().x, true, close, add);
    resp
}

/// Menú que nace del botón que lo abre, en `origin`, y vuelve a él al cerrarse. Mientras se
/// va solo se repite su último dibujo: ya no se puede pulsar nada.
pub(crate) fn popup(ui: &Ui, id: egui::Id, anchor: &Response, origin: f32, above: bool, close: egui::PopupCloseBehavior, add: impl FnOnce(&mut Ui)) {
    let ctx = ui.ctx();
    let open = ui.memory(|m| m.is_popup_open(id));
    let time = if open { 0.2 } else { 0.13 };
    let t = ctx.animate_bool_with_time_and_easing(id.with("open"), open, time, egui::emath::easing::cubic_out);
    let layer = egui::LayerId::new(egui::Order::Foreground, id);
    let last = id.with("last");
    if t <= 0.0 && !open {
        ctx.data_mut(|d| d.remove::<std::sync::Arc<Vec<egui::epaint::ClippedShape>>>(last));
        return;
    }
    let (edge, pivot, away) = if above { (anchor.rect.left_top(), Align2::LEFT_BOTTOM, 1.0) } else { (anchor.rect.left_bottom(), Align2::LEFT_TOP, -1.0) };
    let from = pos2(origin, edge.y).to_vec2();
    let scale = egui::lerp(0.94..=1.0, t);
    let place = egui::emath::TSTransform::from_translation(from + vec2(0.0, (1.0 - t) * 10.0 * away)) * egui::emath::TSTransform::from_scaling(scale) * egui::emath::TSTransform::from_translation(-from);
    ctx.set_transform_layer(layer, place);
    if !open {
        let shapes = ctx.data(|d| d.get_temp::<std::sync::Arc<Vec<egui::epaint::ClippedShape>>>(last));
        let mut p = ctx.layer_painter(layer);
        p.set_opacity(t);
        for s in shapes.iter().flat_map(|s| s.iter()) {
            p.with_clip_rect(s.clip_rect).add(s.shape.clone());
        }
        return;
    }
    let frame = egui::Frame::popup(ui.style());
    let area = egui::Area::new(id).kind(egui::UiKind::Popup).order(egui::Order::Foreground).fixed_pos(edge).default_width(0.0).pivot(pivot).fade_in(false);
    let shown = area.show(ctx, |ui| {
        ui.set_opacity(t);
        frame.show(ui, |ui| ui.with_layout(Layout::top_down_justified(Align::LEFT), add));
    });
    let shapes: Vec<_> = ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().cloned().collect()).unwrap_or_default());
    ctx.data_mut(|d| d.insert_temp(last, std::sync::Arc::new(shapes)));
    let outside = anchor.clicked_elsewhere() && (matches!(close, egui::PopupCloseBehavior::CloseOnClick) || shown.response.clicked_elsewhere());
    if outside || ui.input(|i| i.key_pressed(Key::Escape)) {
        ui.memory_mut(|m| m.close_popup());
    }
}

pub(crate) fn primary_button(ui: &mut Ui, label: &str) -> Response {
    ui.add(egui::Button::new(bold(label, 14.0).color(th().on_accent)).fill(th().accent).corner_radius(17).min_size(vec2(0.0, 34.0)))
        .on_hover_cursor(CursorIcon::PointingHand)
}

/// Botón redondo grande de reproducir.
fn play_circle(ui: &mut Ui, rect: Rect, icon: char, tip: &str) -> Response {
    let resp = ui.interact(rect, ui.id().with((tip, rect.min.x as i32, rect.min.y as i32)), Sense::click());
    let r = rect.width() * if resp.hovered() { 0.52 } else { 0.5 };
    ui.painter().circle_filled(rect.center(), r, th().text);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, icon_font(rect.width() * 0.42), th().sidebar);
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

pub(crate) fn chip(ui: &mut Ui, label: &str, on: bool) -> Response {
    chip_sized(ui, label, on, 13.0)
}
pub(crate) fn chip_sized(ui: &mut Ui, label: &str, on: bool, size: f32) -> Response {
    let (fill, color) = if on { (th().text, th().sidebar) } else { (th().field, th().text) };
    ui.add(egui::Button::new(RichText::new(label).size(size).color(color)).fill(fill).corner_radius(14).min_size(vec2(0.0, 28.0)))
        .on_hover_cursor(CursorIcon::PointingHand)
}

/// Barra deslizante fina: devuelve (valor mientras se arrastra, valor al soltar).
fn thin_slider(ui: &mut Ui, id: &str, rect: Rect, frac: f32) -> (Option<f32>, Option<f32>) {
    let hit = rect.expand2(vec2(6.0, 8.0));
    let resp = ui.interact(hit, ui.id().with(id), Sense::click_and_drag());
    let at = |p: Pos2| ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    let live = resp.interact_pointer_pos().map(at);
    let f = live.unwrap_or(frac).clamp(0.0, 1.0);
    let hot = resp.hovered() || resp.dragged();
    ui.painter().rect_filled(rect, 2.0, th().selected);
    let filled = Rect::from_min_max(rect.min, pos2(rect.left() + rect.width() * f, rect.bottom()));
    ui.painter().rect_filled(filled, 2.0, if hot { th().accent } else { th().text });
    if hot {
        ui.painter().circle_filled(pos2(filled.right(), rect.center().y), 6.0, th().text);
    }
    let done = (resp.clicked() || resp.drag_stopped()).then_some(f);
    (if resp.dragged() || resp.is_pointer_button_down_on() { Some(f) } else { None }, done)
}

pub(crate) fn section(ui: &mut Ui, title: &str) {
    ui.add_space(14.0);
    ui.label(bold(title, 20.0));
    ui.add_space(2.0);
}

fn heart(ui: &mut Ui, rect: Rect, app: &MicroMusicApp, uri: &str, size: f32, only_if_saved: bool, actions: &mut Actions) {
    if uri.is_empty() || uri.starts_with("spotify:local:") {
        return;
    }
    let saved = match app.saved.get(uri) {
        Some(s) => *s,
        None => {
            app.want_saved.borrow_mut().insert(uri.to_owned());
            false
        }
    };
    if !saved && only_if_saved {
        return;
    }
    let (icon, color, tip) = if saved { (ic::HEART_FILL, th().accent, "Quitar de tu biblioteca") } else { (ic::HEART, th().muted, "Guardar en tu biblioteca") };
    if icon_at(ui, rect, icon, size, color, tip).clicked() {
        actions.push(Action::Save(uri.to_owned(), !saved));
    }
}

/// Enlace web de una URI: spotify:album:x → https://open.spotify.com/album/x
fn web_url(uri: &str) -> String {
    let mut p = uri.split(':');
    let (service, kind, id) = (p.next().unwrap_or(""), p.next().unwrap_or(""), p.next().unwrap_or(""));
    if service != "youtube" {
        return format!("https://open.spotify.com/{kind}/{id}");
    }
    let path = match kind {
        "track" => "watch?v=",
        "playlist" => "playlist?list=",
        "artist" => "channel/",
        _ => "browse/",
    };
    format!("https://music.youtube.com/{path}{id}")
}

// ───────────────────────────── Tarjetas ─────────────────────────────

pub(crate) const CARD: f32 = 150.0;
/// Portada y sus dos líneas de texto.
pub(crate) const CARD_H: f32 = CARD + 48.0;
pub(crate) const CARD_GAP: Vec2 = vec2(18.0, 16.0);

pub(crate) struct Card<'a> {
    pub(crate) title: &'a str,
    pub(crate) subtitle: &'a str,
    pub(crate) image: Option<String>,
    pub(crate) round: bool,
    pub(crate) icon: char,
    /// Contexto que reproduce el botón ▶ de la tarjeta.
    pub(crate) play: Option<Action>,
    pub(crate) open: Option<Action>,
    pub(crate) uri: &'a str,
    /// La misma canción en el otro servicio.
    pub(crate) twin: Option<&'a str>,
}

pub(crate) fn card(ui: &mut Ui, c: Card, actions: &mut Actions) {
    let (rect, resp) = ui.allocate_exact_size(vec2(CARD, CARD_H), Sense::click());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let img = Rect::from_min_size(rect.min, Vec2::splat(CARD));
    let play_rect = Rect::from_center_size(img.right_bottom() - vec2(26.0, 26.0), Vec2::splat(40.0));
    let hovered = ui.rect_contains_pointer(rect);
    let radius = if c.round { CARD / 2.0 } else { 6.0 };
    cover(ui, img, c.image.as_deref(), radius, c.icon);
    if hovered {
        ui.painter().rect_filled(img, radius, Color32::from_black_alpha(70));
    }
    let w = CARD - marks::width(c.uri, c.twin);
    text_bold(ui, pos2(img.left(), img.bottom() + 8.0), c.title, 14.0, th().text, w);
    text(ui, pos2(img.left(), img.bottom() + 28.0), c.subtitle, 12.0, th().muted, w);
    marks::paint(ui.painter(), pos2(img.right(), img.bottom() + 27.0), c.uri, c.twin, 1.0);
    if let (true, Some(play)) = (hovered, c.play) {
        if play_circle(ui, play_rect, ic::PLAY, "Reproducir").clicked() {
            actions.push(play);
        }
    }
    if let (true, Some(open)) = (resp.clicked(), c.open) {
        actions.push(open);
    }
    if !c.uri.is_empty() {
        resp.on_hover_cursor(CursorIcon::PointingHand).context_menu(|ui| link_menu(ui, c.uri, actions));
    }
}

pub(crate) fn link_menu(ui: &mut Ui, uri: &str, actions: &mut Actions) {
    if ui.button("Copiar enlace").clicked() {
        actions.push(Action::Copy(web_url(uri)));
        ui.close_menu();
    }
    if ui.button(if uri.starts_with("youtube:") { "Abrir en YouTube Music" } else { "Abrir en Spotify" }).clicked() {
        actions.push(Action::Open(web_url(uri)));
        ui.close_menu();
    }
}

pub(crate) fn nav(uri: &str) -> Option<Action> {
    View::from_uri(uri).map(Action::Nav)
}

fn playlist_card(ui: &mut Ui, p: &Playlist, actions: &mut Actions) {
    let c = Card {
        title: &p.name,
        subtitle: p.owner.display_name.as_deref().unwrap_or(""),
        image: api::pick_image(&p.images, 160),
        round: false,
        icon: ic::NOTE,
        play: Some(Action::PlayContext(p.uri.clone(), false)),
        open: nav(&p.uri),
        uri: &p.uri,
        twin: None,
    };
    card(ui, c, actions);
}

/// En la página del artista (`own_page`) sobra repetir su nombre y el tipo de disco.
fn album_card(ui: &mut Ui, a: &AlbumRef, own_page: bool, actions: &mut Actions) {
    let year: String = a.release_date.as_deref().unwrap_or("").chars().take(4).collect();
    let kind = match a.album_type.as_deref() {
        Some("single") => "Sencillo",
        Some("compilation") => "Recopilatorio",
        _ => "",
    };
    let artists = api::artist_names(&a.artists);
    let parts = if own_page { vec![year.as_str()] } else { vec![year.as_str(), kind, artists.as_str()] };
    let subtitle = parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    card(
        ui,
        Card {
            title: &a.name,
            subtitle: &subtitle,
            image: api::pick_image(&a.images, 160),
            round: false,
            icon: ic::NOTE,
            play: Some(Action::PlayContext(a.uri.clone(), false)),
            open: nav(&a.uri),
            uri: &a.uri,
            twin: None,
        },
        actions,
    );
}

pub(crate) fn artist_card(ui: &mut Ui, a: &Artist, actions: &mut Actions) {
    card(
        ui,
        Card {
            title: &a.name,
            subtitle: "",
            image: api::pick_image(&a.images, 160),
            round: true,
            icon: ic::PERSON,
            play: Some(Action::PlayContext(a.uri.clone(), false)),
            open: nav(&a.uri),
            uri: &a.uri,
            twin: None,
        },
        actions,
    );
}

fn show_card(ui: &mut Ui, s: &Show, actions: &mut Actions) {
    card(
        ui,
        Card {
            title: &s.name,
            subtitle: s.publisher.as_deref().unwrap_or("Podcast"),
            image: api::pick_image(&s.images, 160),
            round: false,
            icon: ic::MIC,
            play: None,
            open: nav(&s.uri),
            uri: &s.uri,
            twin: None,
        },
        actions,
    );
}

/// Fila horizontal de tarjetas con desplazamiento lateral.
pub(crate) fn shelf(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    ScrollArea::horizontal().id_salt(id).auto_shrink([false, true]).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = CARD_GAP.x;
            add(ui);
        });
        ui.add_space(8.0);
    });
}

/// Tarjetas en varias líneas.
fn card_grid(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = CARD_GAP;
        add(ui);
    });
}

// ───────────────────────────── Filas de canciones ─────────────────────────────

pub(crate) const ROW_H: f32 = 52.0;

#[derive(Clone, Copy)]
pub(crate) struct RowOpts {
    pub(crate) src: ListSrc,
    pub(crate) show_cover: bool,
    pub(crate) show_album: bool,
    pub(crate) editable: bool,
    /// Se puede reordenar arrastrando (playlist propia, sin filtro ni orden).
    pub(crate) reorder: bool,
}

/// Con menos ancho que este, el álbum dejaría los títulos sin sitio.
pub(crate) const ALBUM_MIN: f32 = 560.0;

/// (x del texto, ancho del título, x del álbum)
pub(crate) fn columns(rect: Rect, show_cover: bool, show_album: bool) -> (f32, f32, f32) {
    let x = rect.left() + if show_cover { 98.0 } else { 48.0 };
    let album_w = if show_album { rect.width() * 0.30 } else { 0.0 };
    let album_x = rect.right() - 128.0 - album_w;
    (x, album_x - x - 16.0, album_x)
}

fn track_header(app: &mut MicroMusicApp, ui: &mut Ui, mut o: RowOpts) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    o.show_album &= rect.width() >= ALBUM_MIN;
    let (x, _, album_x) = columns(rect, o.show_cover, o.show_album);
    let mut head = |ui: &mut Ui, left: f32, label: &str, sort: Sort| {
        let on = app.sort == sort;
        let arrow = if !on || sort == Sort::Default { "" } else if app.sort_desc { " ▼" } else { " ▲" };
        let r = text(ui, pos2(left, rect.top() + 4.0), &format!("{label}{arrow}"), 12.0, if on && sort != Sort::Default { th().accent } else { th().muted }, 160.0);
        let resp = ui.interact(r.expand(4.0), ui.id().with(("sort", label)), Sense::click());
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            // Un clic ordena, otro invierte y el tercero vuelve al orden original.
            match (on, app.sort_desc) {
                (false, _) => (app.sort, app.sort_desc) = (sort, false),
                (true, false) => app.sort_desc = true,
                (true, true) => (app.sort, app.sort_desc) = (Sort::Default, false),
            }
        }
        r.right()
    };
    head(ui, rect.left() + 18.0, "#", Sort::Default);
    let end = head(ui, x, "Título", Sort::Title);
    head(ui, end + 18.0, "Artista", Sort::Artist);
    if o.show_album {
        head(ui, album_x, "Álbum", Sort::Album);
    }
    head(ui, rect.right() - 92.0, "Duración", Sort::Duration);
    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0_f32, th().hover));
}

pub(crate) fn track_row(app: &MicroMusicApp, ui: &mut Ui, pos: usize, t: &Track, mut o: RowOpts, actions: &mut Actions) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click_and_drag());
    o.show_album &= rect.width() >= ALBUM_MIN;
    if !ui.is_rect_visible(rect) {
        return;
    }
    let playing = !t.uri.is_empty() && t.uri == app.now.uri;
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, 6.0, th().hover);
        if !t.is_local {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }
    let (x, mut title_w, album_x) = columns(rect, o.show_cover, o.show_album);
    // En una playlist o un disco son todas del mismo: ya lo dice la cabecera.
    if !matches!(o.src, ListSrc::Content | ListSrc::Popular) {
        marks::paint(ui.painter(), pos2(x + title_w, rect.center().y), &t.uri, t.twin.as_deref(), 1.0);
        title_w -= marks::width(&t.uri, t.twin.as_deref());
    }

    // Arrastrar: reordenar en tu playlist o soltar sobre una playlist de la barra lateral.
    if !t.is_local {
        resp.dnd_set_drag_payload(DragTrack { pos, uri: t.uri.clone() });
    }
    drag_label(ui, &resp, &t.name);
    if o.reorder {
        if let Some(d) = resp.dnd_hover_payload::<DragTrack>() {
            let y = if d.pos < pos { rect.bottom() } else { rect.top() };
            ui.painter().hline(rect.x_range(), y, Stroke::new(2.0_f32, th().accent));
        }
        if let Some(d) = resp.dnd_release_payload::<DragTrack>() {
            actions.push(Action::Move(d.pos, pos));
        }
    }

    let index_pos = pos2(rect.left() + 24.0, rect.center().y);
    if hovered && !t.is_local {
        let icon = if playing && app.now.playing { ic::PAUSE } else { ic::PLAY };
        ui.painter().text(index_pos, Align2::CENTER_CENTER, icon, icon_font(14.0), th().text);
    } else if playing {
        ui.painter().text(index_pos, Align2::CENTER_CENTER, ic::VOLUME, icon_font(14.0), th().playing);
    } else {
        ui.painter().text(index_pos, Align2::CENTER_CENTER, pos + 1, FontId::proportional(13.5), th().muted);
    }
    if o.show_cover {
        let r = Rect::from_center_size(pos2(rect.left() + 68.0, rect.center().y), Vec2::splat(40.0));
        cover(ui, r, t.cover(64).as_deref(), 4.0, if t.is_episode() { ic::MIC } else { ic::NOTE });
    }
    let title_color = if t.is_local { th().muted } else if playing { th().playing } else { th().text };
    text(ui, pos2(x, rect.top() + 7.0), &t.name, 14.5, title_color, title_w);

    // Segunda línea: artistas (cada uno es un enlace) o datos del episodio.
    let mut cx = x;
    let y = rect.top() + 28.0;
    if t.explicit {
        let b = Rect::from_min_size(pos2(cx, y + 2.0), Vec2::splat(13.0));
        ui.painter().rect_filled(b, 2.0, th().muted);
        ui.painter().text(b.center(), Align2::CENTER_CENTER, "E", FontId::proportional(9.5), th().bg);
        cx += 18.0;
    }
    if t.is_episode() {
        let mut parts = vec![api::artist_names(&t.artists)];
        parts.extend(t.release_date.clone());
        match &t.resume_point {
            Some(r) if r.fully_played => parts.push("Escuchado".into()),
            Some(r) if r.resume_position_ms > 0 => {
                parts.push(format!("Quedan {} min", t.duration_ms.saturating_sub(r.resume_position_ms) / 60_000 + 1))
            }
            _ => {}
        }
        parts.retain(|p| !p.is_empty());
        text(ui, pos2(cx, y), &parts.join(" · "), 12.5, th().muted, title_w - (cx - x));
    } else {
        for (i, a) in t.artists.iter().enumerate() {
            let left = title_w - (cx - x);
            if left < 20.0 {
                break;
            }
            let label = if i + 1 < t.artists.len() { format!("{},", a.name) } else { a.name.clone() };
            let r = Rect::from_min_size(pos2(cx, y), vec2(0.0, 16.0));
            let over = hovered && ui.ctx().pointer_hover_pos().is_some_and(|p| p.y >= r.top() && p.y <= r.bottom() + 2.0);
            let r = text(ui, r.min, &label, 12.5, if over { th().text } else { th().muted }, left);
            if nav(&a.uri).is_some() && hovered {
                let link = ui.interact(r, resp.id.with(("artist", i)), Sense::click());
                if link.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    actions.extend(nav(&a.uri));
                }
            }
            cx = r.right() + 5.0;
        }
    }
    if let (true, Some(a)) = (o.show_album, &t.album) {
        let r = text(ui, pos2(album_x, rect.center().y - 9.0), &a.name, 13.0, th().muted, rect.right() - 140.0 - album_x);
        if hovered && nav(&a.uri).is_some() {
            let link = ui.interact(r, resp.id.with("album"), Sense::click());
            if link.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                actions.extend(nav(&a.uri));
            }
        }
    }
    let cy = rect.center().y;
    // En «Canciones que te gustan» todas lo tienen: marcarlo no diría nada.
    if hovered || app.view != View::Liked {
        heart(ui, Rect::from_center_size(pos2(rect.right() - 110.0, cy), Vec2::splat(28.0)), app, &t.uri, 14.0, !hovered, actions);
    }
    ui.painter().text(pos2(rect.right() - 44.0, cy), Align2::RIGHT_CENTER, fmt_ms(t.duration_ms), FontId::proportional(13.0), th().muted);
    if !t.is_local {
        ui.push_id((o.src as u8, pos), |ui| {
            let r = Rect::from_center_size(pos2(rect.right() - 20.0, cy), Vec2::splat(28.0));
            icon_menu(ui, r, ic::MORE, 14.0, if hovered { th().text } else { Color32::TRANSPARENT }, |ui| track_menu(app, ui, t, o.editable, actions));
        });
        if resp.clicked() {
            actions.push(if playing { Action::Ctl(Ctl::TogglePlay) } else { Action::PlayAt(o.src, pos) });
        }
        resp.context_menu(|ui| track_menu(app, ui, t, o.editable, actions));
    }
}

/// El nombre de lo que se arrastra, junto al ratón.
pub(crate) fn drag_label(ui: &Ui, resp: &Response, name: &str) {
    let Some(p) = ui.ctx().pointer_interact_pos().filter(|_| resp.dragged()) else { return };
    egui::Area::new(egui::Id::new("dragging")).order(egui::Order::Tooltip).interactable(false).fixed_pos(p + vec2(14.0, 10.0)).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(name));
    });
}

fn track_menu(app: &MicroMusicApp, ui: &mut Ui, t: &Track, editable: bool, actions: &mut Actions) {
    ui.set_min_width(210.0);
    let mut item = |ui: &mut Ui, label: &str, a: Action| {
        if ui.button(label).clicked() {
            actions.push(a);
            ui.close_menu();
        }
    };
    item(ui, "Añadir a la cola", Action::Queue(t.uri.clone()));
    let saved = app.saved.get(&t.uri).copied().unwrap_or(false);
    item(ui, if saved { "Quitar de Me gusta" } else { "Guardar en Me gusta" }, Action::Save(t.uri.clone(), !saved));
    ui.menu_button("Añadir a playlist", |ui| {
        ui.set_min_width(200.0);
        if ui.button("Nueva playlist…").clicked() {
            actions.push(Action::Dialog(Dialog::Playlist(PlaylistForm { name: t.name.clone(), add: vec![t.uri.clone()], ..Default::default() })));
            ui.close_menu();
        }
        ui.separator();
        ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for p in &app.library {
                let Some(id) = &p.editable_id else { continue };
                if ui.button(&p.title).clicked() {
                    actions.push(Action::AddTo { id: id.clone(), name: p.title.clone(), uri: t.uri.clone() });
                    ui.close_menu();
                }
            }
        });
    });
    let mut item = |ui: &mut Ui, label: &str, a: Action| {
        if ui.button(label).clicked() {
            actions.push(a);
            ui.close_menu();
        }
    };
    if editable {
        item(ui, "Quitar de esta playlist", Action::RemoveFrom(t.uri.clone()));
    }
    ui.separator();
    if let Some(a) = t.album.as_ref().and_then(|a| nav(&a.uri)) {
        item(ui, "Ir al álbum", a);
    }
    for a in &t.artists {
        if let Some(n) = nav(&a.uri) {
            item(ui, &format!("Ir a {}", a.name), n);
        }
    }
    ui.separator();
    link_menu(ui, &t.uri, actions);
}

// ───────────────────────────── Entrada principal ─────────────────────────────

/// Aire a cada lado del contenido, en todas las pantallas.
const SIDE: i8 = 32;

pub fn draw(app: &mut MicroMusicApp, ctx: &egui::Context) {
    if app.setup.is_some() {
        crate::setup::draw(app, ctx);
        toast(app, ctx);
        crate::frame::show(ctx, false);
        return;
    }
    marks::show(app.config.fused);
    let mut actions = Vec::new();
    shortcuts(app, ctx, &mut actions);

    if app.mini {
        mini_player(app, ctx, &mut actions);
    } else {
        player_bar(app, ctx, &mut actions);
        crate::nav::sidebar(app, ctx, &mut actions);
        queue_panel(app, ctx, &mut actions);
        egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(th().bg).inner_margin(egui::Margin { left: SIDE, right: SIDE, top: 14, bottom: 0 }))
            .show(ctx, |ui| {
                top_bar(app, ui, &mut actions);
                banner(app, ui, &mut actions);
                let slide = ctx.animate_bool_with_time_and_easing(egui::Id::new("now-slide"), app.show_now, 0.38, egui::emath::easing::cubic_in_out);
                // Siempre en la misma capa, también quieta: si cambiara al empezar a salir, egui
                // la daría por nueva y durante un instante se vería lo de detrás.
                if slide > 0.0 {
                    now_sliding(app, ui, slide, &mut actions);
                }
                crate::covers::keep_behind(ctx, slide >= 1.0);
                if slide >= 1.0 {
                    return;
                }
                match app.view.clone() {
                    View::Settings => crate::settings::view(app, ui, &mut actions),
                    _ if app.api.is_none() => welcome_view(app, ui, &mut actions),
                    View::Search => search_view(app, ui, &mut actions),
                    View::Library => library_view(app, ui, &mut actions),
                    View::Dj => dj_view(app, ui, &mut actions),
                    View::Profile => crate::profile::view(app, ui, &mut actions),
                    View::Stats => crate::profile::stats_view(app, ui, &mut actions),
                    _ => content_view(app, ui, &mut actions),
                }
            });
        dialog(app, ctx, &mut actions);
        if app.show_update && app.dialog.is_none() {
            update_dialog(&app.update, ctx, &mut actions);
        }
    }
    toast(app, ctx);
    crate::frame::show(ctx, app.mini);

    for a in actions {
        apply(app, ctx, a);
    }
}

fn apply(app: &mut MicroMusicApp, ctx: &egui::Context, action: Action) {
    match action {
        Action::Nav(v) => {
            if app.view == View::Search && v != View::Search {
                app.remember_search();
            }
            app.navigate(v)
        }
        Action::Back => app.back(),
        Action::Forward => app.go_forward(),
        Action::PlayAt(ListSrc::Content, i) => app.play_visible(i),
        Action::PlayAt(ListSrc::Dj, i) => app.play_dj(i),
        Action::PlayDj => app.play_dj(0),
        Action::NextDjBlock => app.next_dj_block(),
        Action::RemixDj => app.remix_dj(),
        Action::PickPicture(p) => app.pick_picture(p),
        Action::PlayAt(src, i) => {
            let tracks: Vec<Track> = match (src, &app.content, &app.search) {
                (ListSrc::Popular, Content::Artist { popular, .. }, _) => popular.clone(),
                (ListSrc::HomeTop, Content::Home { top_tracks, .. }, _) => top_tracks.clone(),
                (ListSrc::ProfileTop, Content::Profile { top_tracks, .. }, _) => top_tracks.clone(),
                (ListSrc::SearchTracks, _, Some(s)) => s.tracks.as_ref().map(|p| p.items.clone()).unwrap_or_default(),
                (ListSrc::SearchEpisodes, _, Some(s)) => {
                    s.episodes.iter().flat_map(|p| p.items.iter().flatten().cloned()).collect()
                }
                _ => return,
            };
            if matches!(src, ListSrc::SearchTracks | ListSrc::SearchEpisodes) {
                app.remember_search();
            }
            app.play_tracks(&tracks.iter().collect::<Vec<_>>(), i, None);
        }
        Action::PlayOne(t) => app.play_tracks(&[&t], 0, None),
        Action::PlayContext(uri, shuffle) => {
            app.play(PlayReq { context_uri: Some(uri), shuffle: shuffle.then_some(true), ..Default::default() })
        }
        Action::PlayList(shuffle) => {
            let Content::Tracks(l) = &app.content else { return };
            let uris: Vec<String> = l.tracks.iter().filter(|t| !t.is_local).map(|t| t.uri.clone()).take(100).collect();
            let context_uri = l.context_uri.clone();
            let full = if app.config.fused && !app.loading { l.tracks.iter().filter(|t| !t.is_local).cloned().collect() } else { Vec::new() };
            app.play(PlayReq { context_uri, uris, shuffle: shuffle.then_some(true), full, ..Default::default() });
        }
        Action::Queue(uri) => app.add_to_queue(uri),
        Action::SkipTo(i) => app.skip_to(i),
        Action::Save(uri, on) => app.set_saved(uri, on),
        Action::AddTo { id, name, uri } => app.add_to_playlist(id, name, uri),
        Action::RemoveFrom(uri) => app.remove_from_playlist(uri),
        Action::Move(from, to) => app.move_track(from, to),
        Action::Dialog(mut d) => {
            if let Dialog::Playlist(f) = &mut d {
                f.on = match (&f.id, app.config.fused) {
                    (_, false) => app.config.service,
                    (Some(id), _) => owner(id),
                    // La canción con la que empieza decide dónde.
                    (None, _) => f.add.first().map_or(app.config.preferred, |u| owner(u)),
                };
            }
            app.dialog = Some(d);
        }
        Action::CloseDialog => {
            // Cerrar mientras se entra es arrepentirse.
            if matches!(app.dialog, Some(Dialog::Jam { .. })) && app.jam.as_ref().is_some_and(|j| !j.ready()) {
                app.leave_jam();
            }
            if let Some(Dialog::News(_)) = app.dialog.take() {
                crate::news::seen(&mut app.config);
            }
        }
        Action::SubmitPlaylist => app.save_playlist_dialog(),
        Action::DeletePlaylist(uri) => {
            app.dialog = None;
            app.delete_playlist(uri);
            app.navigate(View::Library);
        }
        Action::ToggleFolder(i) => app.toggle_folder(i),
        Action::MoveToFolder(uri, to) => app.move_to_folder(&uri, to),
        Action::RemoveFolder(i) => app.remove_folder(i),
        Action::SubmitFolder => app.save_folder_dialog(),
        Action::CountStats(on) => {
            app.set_counting(on);
        }
        Action::ClearStats => {
            app.dialog = None;
            app.clear_stats();
        }
        Action::Service(s) => app.set_service(s),
        Action::Link(s) => app.link(s),
        Action::Unlink(s) => app.unlink(s),
        Action::Fuse(on) => app.set_fused(on),
        Action::Prefer(s) => app.set_preferred(s),
        Action::Exclusive(on) => {
            app.config.exclusive = on;
            app.config.save();
            app.start_soloist();
        }
        Action::Copy(s) => {
            ctx.copy_text(s);
            app.notify("Enlace copiado", false);
        }
        Action::Open(url) => {
            if open::that(url).is_err() {
                app.notify("No se pudo abrir el navegador", true);
            }
        }
        Action::Login => app.login(),
        Action::SearchTyped => app.search_changed(),
        Action::SearchNow => app.run_search(),
        Action::SearchTab(t) => {
            app.search_tab = t;
            app.search = None;
            app.search_more = false;
            app.run_search();
        }
        Action::SearchRecent(q) => {
            app.search_query = q;
            app.run_search();
        }
        Action::SearchMore => app.search_next_page(),
        Action::ClearRecent => {
            app.config.recent_searches.clear();
            app.config.save();
        }
        Action::TopRange(r) => {
            app.top_range = r;
            // Se queda la cabecera y las filas pasan a ser siluetas.
            if let Content::Tracks(l) = &mut app.content {
                l.tracks.clear();
            }
            app.load_view();
        }
        Action::Reload => {
            app.reload();
        }
        Action::StartSoloist => app.start_soloist(),
        Action::StopSoloist => app.stop_soloist(),
        Action::UpdateSoloist => app.update_soloist(),
        Action::CheckUpdates => app.check_updates(true),
        Action::InstallUpdate => app.install_update(),
        Action::ShowUpdate(on) => app.show_update = on,
        Action::OpenSetup => app.setup = Some(crate::setup::Setup::at(0)),
        Action::SaveSettings => app.save_settings(),
        Action::TransferHere => app.transfer_to_soloist(),
        Action::Transfer(id, name) => app.transfer(id, name),
        Action::LoadDevices => app.load_devices(),
        Action::Ctl(c) => app.control(c),
        Action::Mute => app.toggle_mute(),
        Action::ToggleQueue => app.toggle_queue_panel(),
        Action::ToggleNow => app.show_now = !app.show_now,
        Action::ToggleMini => toggle_mini(app, ctx),
        Action::EnterJam(code, name) => app.enter_jam(&code, &name),
        Action::LeaveJam => app.leave_jam(),
        Action::JamGo(id) => app.jam_send(json!({ "t": "jump", "id": id })),
        Action::JamDrop(id) => app.jam_send(json!({ "t": "remove", "id": id })),
        Action::SetSleep(s) => {
            app.sleep = s;
            app.notify(if s.is_some() { "Temporizador activado" } else { "Temporizador apagado" }, false);
        }
    }
}

pub(crate) fn toggle_mini(app: &mut MicroMusicApp, ctx: &egui::Context) {
    use egui::ViewportCommand as V;
    app.mini = !app.mini;
    let (min, size, level) = if app.mini {
        app.mini_prev_size = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size())).unwrap_or(app.mini_prev_size);
        (vec2(300.0, 142.0), vec2(380.0, 142.0), egui::WindowLevel::AlwaysOnTop)
    } else {
        (vec2(820.0, 520.0), app.mini_prev_size, egui::WindowLevel::Normal)
    };
    ctx.send_viewport_cmd(V::MinInnerSize(crate::frame::without_title(ctx, min)));
    ctx.send_viewport_cmd(V::InnerSize(crate::frame::without_title(ctx, size)));
    ctx.send_viewport_cmd(V::WindowLevel(level));
}

fn shortcuts(app: &MicroMusicApp, ctx: &egui::Context, actions: &mut Actions) {
    // Botones laterales del ratón.
    ctx.input(|i| {
        if i.pointer.button_pressed(egui::PointerButton::Extra1) {
            actions.push(Action::Back);
        }
        if i.pointer.button_pressed(egui::PointerButton::Extra2) {
            actions.push(Action::Forward);
        }
    });
    let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
    if app.dialog.is_some() {
        if hit(Modifiers::NONE, Key::Escape) {
            actions.push(Action::CloseDialog);
        }
        return;
    }
    if hit(Modifiers::NONE, Key::F11) {
        let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
    }
    for k in [Key::K, Key::L] {
        if hit(Modifiers::CTRL, k) {
            actions.push(Action::Nav(View::Search));
        }
    }
    let n = &app.now;
    if hit(Modifiers::CTRL, Key::N) {
        actions.push(new_playlist());
    }
    if hit(Modifiers::ALT, Key::ArrowLeft) {
        actions.push(Action::Back);
    }
    if hit(Modifiers::ALT, Key::ArrowRight) {
        actions.push(Action::Forward);
    }
    if ctx.wants_keyboard_input() {
        return; // escribiendo en un campo de texto
    }
    if hit(Modifiers::NONE, Key::Space) {
        actions.push(Action::Ctl(Ctl::TogglePlay));
    }
    if hit(Modifiers::CTRL, Key::ArrowRight) {
        actions.push(Action::Ctl(Ctl::Next));
    }
    if hit(Modifiers::CTRL, Key::ArrowLeft) {
        actions.push(Action::Ctl(Ctl::Prev));
    }
    if hit(Modifiers::CTRL, Key::ArrowUp) {
        actions.push(Action::Ctl(Ctl::Volume((n.volume + 5).min(100))));
    }
    if hit(Modifiers::CTRL, Key::ArrowDown) {
        actions.push(Action::Ctl(Ctl::Volume(n.volume.saturating_sub(5))));
    }
    if hit(Modifiers::SHIFT, Key::ArrowRight) {
        actions.push(Action::Ctl(Ctl::Seek(n.position() + 5000)));
    }
    if hit(Modifiers::SHIFT, Key::ArrowLeft) {
        actions.push(Action::Ctl(Ctl::Seek(n.position().saturating_sub(5000))));
    }
    if hit(Modifiers::CTRL, Key::S) {
        actions.push(Action::Ctl(Ctl::Shuffle(!n.shuffle)));
    }
    if hit(Modifiers::CTRL, Key::R) {
        actions.push(Action::Ctl(Ctl::Repeat(n.repeat.next())));
    }
    if hit(Modifiers::NONE, Key::M) {
        actions.push(Action::Mute);
    }
    if hit(Modifiers::NONE, Key::Q) {
        actions.push(Action::ToggleQueue);
    }
    if app.show_now && hit(Modifiers::NONE, Key::Escape) {
        actions.push(Action::ToggleNow);
    }
}

pub(crate) fn new_playlist() -> Action {
    Action::Dialog(Dialog::Playlist(PlaylistForm::default()))
}

// ───────────────────────────── Paneles ─────────────────────────────

/// El logo dibujado con el pintor: la "M" de barras con su punto.
pub(crate) fn logo(ui: &Ui, rect: Rect) {
    let s = rect.width() / 512.0;
    let p = ui.painter();
    p.rect_filled(rect, 116.0 * s, Color32::from_rgb(0x5a, 0x3e, 0xcc));
    for (x, a, b) in [(112.0, 138.0, 374.0), (184.0, 172.0, 296.0), (328.0, 172.0, 296.0), (400.0, 138.0, 374.0)] {
        let r = Rect::from_min_max(rect.min + vec2(x - 26.0, a) * s, rect.min + vec2(x + 26.0, b) * s);
        p.rect_filled(r, 26.0 * s, Color32::from_rgb(0xf6, 0xf1, 0xe6));
    }
    p.circle_filled(rect.min + vec2(256.0, 306.0) * s, 32.0 * s, Color32::from_rgb(0xff, 0xb4, 0x54));
}

/// Botón translúcido de reproducir sobre una portada pequeña. `true` si el ratón está encima.
pub(crate) fn cover_play(ui: &mut Ui, img: Rect, app: &MicroMusicApp, uri: &str, actions: &mut Actions) -> bool {
    let current = !uri.is_empty() && uri == app.now.context_uri;
    let (icon, tip) = if current && app.now.playing { (ic::PAUSE, "Pausa") } else { (ic::PLAY, "Reproducir") };
    let resp = ui.interact(img, ui.id().with(("play", uri)), Sense::click());
    let hot = resp.hovered();
    ui.painter().rect_filled(img, 4.0, Color32::from_black_alpha(if hot { 175 } else { 125 }));
    ui.painter().text(img.center(), Align2::CENTER_CENTER, icon, icon_font(if hot { 19.0 } else { 17.0 }), Color32::WHITE);
    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
        actions.push(if current { Action::Ctl(Ctl::TogglePlay) } else { Action::PlayContext(uri.to_owned(), false) });
    }
    hot
}

fn top_bar(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let dim = |on: bool| if on { th().text } else { th().text.gamma_multiply(0.16) };
        if icon_button(ui, ic::BACK, 15.0, dim(app.can_go_back()), "Atrás").clicked() {
            actions.push(Action::Back);
        }
        if icon_button(ui, ic::FORWARD, 15.0, dim(app.can_go_forward()), "Adelante").clicked() {
            actions.push(Action::Forward);
        }
        if app.is_slow() {
            ui.add_space(8.0);
            let who = if app.config.fused { "Esto" } else { app.config.service.name() };
            ui.label(muted(format!("{who} tarda más de lo normal. Seguimos intentándolo…")));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // Recordatorio discreto si se dejó para más tarde.
            if !app.show_update && !matches!(app.update, Update::None) {
                // Con la cola abierta, los botones de la ventana quedan encima de ella.
                let taken = if app.show_queue { 0.0 } else { crate::frame::reserved(ui.ctx()) - SIDE as f32 };
                ui.add_space(taken.max(0.0) + 6.0);
                if primary_button(ui, "Actualizar").on_hover_text("Hay una versión nueva de MicroMusic").clicked() {
                    actions.push(Action::ShowUpdate(true));
                }
            }
        });
    });
    ui.add_space(6.0);
}

/// Avisos que requieren algo del usuario, siempre con un único botón que lo resuelve.
fn banner(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let mut show = |ui: &mut Ui, title: &str, body: &str, button: Option<(&str, Action)>| {
        egui::Frame::default().fill(th().banner).corner_radius(8).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width() - 10.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 190.0).max(200.0));
                    ui.label(bold(title, 14.5));
                    if !body.is_empty() {
                        ui.label(muted(body));
                    }
                });
                if let Some((label, a)) = button {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary_button(ui, label).clicked() {
                            actions.push(a);
                        }
                    });
                }
            });
        });
        ui.add_space(8.0);
    };
    let renewal = app.api.as_ref().filter(|_| app.user.is_some()).and_then(|a| a.renewal_reason());
    if app.updating {
        show(ui, "Actualizando el reproductor…", "Se descarga de Spotify y se instala solo. Tarda unos segundos.", None);
    } else if app.sol.days_left == Some(0) {
        show(ui, "El reproductor ha caducado", "Spotify obliga a renovarlo cada 90 días.", Some(("Actualizar", Action::UpdateSoloist)));
    } else if let (Some(why), false) = (renewal, app.login_pending) {
        show(ui, "Renueva el acceso a Spotify", &why, Some(("Renovar acceso", Action::Login)));
    } else if app.soloist.is_some() && app.sol.connected && !app.sol.logged_in {
        show(
            ui,
            "Empareja el reproductor (solo la primera vez)",
            &format!("Abre Spotify en tu móvil, en la misma Wi-Fi, toca el icono de dispositivos y elige «{}».", app.config.device_name),
            None,
        );
    }
}

fn play_controls(app: &MicroMusicApp, ui: &mut Ui, center: Pos2, actions: &mut Actions) {
    let n = &app.now;
    let at = |dx: f32| Rect::from_center_size(center + vec2(dx, 0.0), Vec2::splat(34.0));
    if icon_at(ui, at(-94.0), ic::SHUFFLE, 15.0, if n.shuffle { th().accent } else { th().muted }, "Aleatorio (Ctrl+S)").clicked() {
        actions.push(Action::Ctl(Ctl::Shuffle(!n.shuffle)));
    }
    if icon_at(ui, at(-48.0), ic::PREV, 16.0, th().text, "Anterior (Ctrl+←)").clicked() {
        actions.push(Action::Ctl(Ctl::Prev));
    }
    let r = Rect::from_center_size(center, Vec2::splat(38.0));
    let (icon, tip) = if n.playing { (ic::PAUSE, "Pausa (Espacio)") } else { (ic::PLAY, "Reproducir (Espacio)") };
    if play_circle(ui, r, icon, tip).clicked() {
        actions.push(Action::Ctl(Ctl::TogglePlay));
    }
    if icon_at(ui, at(48.0), ic::NEXT, 16.0, th().text, "Siguiente (Ctrl+→)").clicked() {
        actions.push(Action::Ctl(Ctl::Next));
    }
    let (icon, color) = match n.repeat {
        Repeat::Off => (ic::REPEAT, th().muted),
        Repeat::Context => (ic::REPEAT, th().accent),
        Repeat::Track => (ic::REPEAT_ONE, th().accent),
    };
    if icon_at(ui, at(94.0), icon, 15.0, color, "Repetir (Ctrl+R)").clicked() {
        actions.push(Action::Ctl(Ctl::Repeat(n.repeat.next())));
    }
}

fn progress(app: &mut MicroMusicApp, ui: &mut Ui, left: f32, right: f32, y: f32, actions: &mut Actions) {
    let dur = app.now.duration_ms.max(1) as f32;
    let pos = app.seek_drag.unwrap_or(app.now.position() as f32);
    let font = FontId::proportional(11.5);
    ui.painter().text(pos2(left + 38.0, y), Align2::RIGHT_CENTER, fmt_ms(pos as u64), font.clone(), th().muted);
    ui.painter().text(pos2(right - 38.0, y), Align2::LEFT_CENTER, fmt_ms(app.now.duration_ms), font, th().muted);
    let bar = Rect::from_min_max(pos2(left + 48.0, y - 2.0), pos2((right - 48.0).max(left + 80.0), y + 2.0));
    let (live, done) = thin_slider(ui, "seek", bar, pos / dur);
    app.seek_drag = live.map(|f| f * dur);
    if let (Some(f), false) = (done, app.now.uri.is_empty()) {
        app.seek_drag = None;
        actions.push(Action::Ctl(Ctl::Seek((f * dur) as u64)));
    }
}

/// Título (enlace al álbum) y artistas (enlaces) de lo que suena. Devuelve dónde acaba el texto.
fn now_titles(app: &MicroMusicApp, ui: &mut Ui, pos: Pos2, w: f32, actions: &mut Actions) -> f32 {
    let n = &app.now;
    let title = if n.title.is_empty() { "Nada sonando" } else { n.title.as_str() };
    let w = w - marks::width(&n.uri, None);
    let r = text_bold(ui, pos, title, 14.5, th().text, w);
    let title_end = r.right();
    if let Some(a) = nav(&n.album_uri) {
        if ui.interact(r, ui.id().with("np-title"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&n.album).clicked() {
            actions.push(a);
        }
    }
    let mut x = pos.x;
    for (i, (name, uri)) in n.artist_links.iter().enumerate() {
        let left = pos.x + w - x;
        if left < 16.0 {
            break;
        }
        let label = if i + 1 < n.artist_links.len() { format!("{name},") } else { name.clone() };
        let r = text(ui, pos2(x, pos.y + 22.0), &label, 12.5, th().muted, left);
        if let Some(a) = nav(uri) {
            if ui.interact(r, ui.id().with(("np-artist", i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                actions.push(a);
            }
        }
        x = r.right() + 5.0;
    }
    let end = title_end.max(x - 5.0);
    let mark = marks::width(&n.uri, None);
    marks::paint(ui.painter(), pos2(end + mark, pos.y + 20.0), &n.uri, None, 1.0);
    end + mark
}

/// Suena en otro aparato: dónde, y cómo traerlo aquí. Va en la barra para no empujar la pantalla.
fn elsewhere(app: &MicroMusicApp, ui: &mut Ui, pos: Pos2, w: f32, actions: &mut Actions) {
    if !(app.sol.logged_in && !app.sol.is_active && app.api.is_some() && app.other_device_active() && app.now.playing) {
        return;
    }
    let r = text(ui, pos, &format!("Suena en {}", app.now.device), 12.0, th().muted, w - 108.0);
    let link = text(ui, pos2(r.right() + 8.0, pos.y), "Pasar a este PC", 12.0, th().accent, 100.0);
    if ui.interact(link.expand(4.0), ui.id().with("elsewhere"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).clicked() {
        actions.push(Action::TransferHere);
    }
}

fn player_bar(app: &mut MicroMusicApp, ctx: &egui::Context, actions: &mut Actions) {
    egui::TopBottomPanel::bottom("player")
        .exact_height(88.0)
        .show_separator_line(false)
        .frame(egui::Frame::default().fill(th().sidebar).inner_margin(egui::Margin::symmetric(14, 8)))
        .show(ctx, |ui| {
            let full = ui.max_rect();
            let side_w = (full.width() * 0.29).clamp(230.0, 360.0);
            let cy = full.center().y;

            // ── Izquierda: carátula + título + me gusta ──
            let img = Rect::from_min_size(pos2(full.left(), cy - 29.0), Vec2::splat(58.0));
            cover(ui, img, app.now.cover.as_deref(), 5.0, ic::NOTE);
            let r = ui.interact(img, ui.id().with("np-cover"), Sense::click());
            if r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Ampliar").clicked() {
                actions.push(Action::ToggleNow);
            }
            let end = now_titles(app, ui, pos2(img.right() + 12.0, cy - 21.0), side_w - 110.0, actions);
            let uri = app.now.uri.clone();
            heart(ui, Rect::from_center_size(pos2(end + 24.0, cy), Vec2::splat(32.0)), app, &uri, 16.0, false, actions);

            // ── Centro: controles + barra de progreso ──
            let (l, r) = (full.left() + side_w + 16.0, full.right() - side_w - 16.0);
            play_controls(app, ui, pos2((l + r) / 2.0, full.top() + 21.0), actions);
            progress(app, ui, l, r, full.bottom() - 11.0, actions);

            // ── Derecha: temporizador, ecualizador, cola, dispositivos, volumen, mini ──
            // En una ventana estrecha se juntan un poco para no pisar los controles.
            let (step, vol_w) = if full.width() < 1000.0 { (27.0, 72.0) } else { (32.0, 88.0) };
            elsewhere(app, ui, pos2(full.right() - 246.0, cy + 18.0), 246.0, actions);
            let mut x = full.right() - 12.0;
            let mut slot = |w: f32| {
                let r = Rect::from_center_size(pos2(x - w / 2.0 + 6.0, cy), Vec2::splat(w.min(30.0)));
                x -= w;
                r
            };
            if icon_at(ui, slot(step), ic::MINI, 14.0, th().muted, "Minirreproductor").clicked() {
                actions.push(Action::ToggleMini);
            }
            let vol = app.volume_drag.unwrap_or(app.now.volume as f32);
            let v = slot(vol_w);
            let bar = Rect::from_center_size(v.center(), vec2(vol_w - 14.0, 4.0));
            let (live, done) = thin_slider(ui, "volume", bar, vol / 100.0);
            app.volume_drag = live.map(|f| f * 100.0);
            if let Some(f) = live {
                app.volume_live((f * 100.0).round() as u8);
            }
            if let Some(f) = done {
                app.volume_drag = None;
                actions.push(Action::Ctl(Ctl::Volume((f * 100.0).round() as u8)));
            }
            let over_volume = ui.rect_contains_pointer(bar.expand2(vec2(40.0, 20.0)));
            let wheel = ui.input(|i| i.raw_scroll_delta.y);
            if over_volume && wheel != 0.0 {
                let by = if wheel > 0.0 { 5 } else { -5 };
                actions.push(Action::Ctl(Ctl::Volume((app.now.volume as i32 + by).clamp(0, 100) as u8)));
            }
            let icon = if vol < 1.0 { ic::MUTE } else if vol < 50.0 { ic::VOLUME_LOW } else { ic::VOLUME };
            if icon_at(ui, slot(step), icon, 15.0, th().muted, "Silenciar (M)").clicked() {
                actions.push(Action::Mute);
            }
            // YouTube Music solo suena en este PC.
            if !app.youtube() {
                let color = if app.other_device_active() { th().accent } else { th().muted };
                let r = icon_popup(ui, slot(step), ic::DEVICES, color, "Dispositivos", |ui| device_menu(app, ui, actions));
                if r.clicked() {
                    actions.push(Action::LoadDevices);
                }
            }
            if icon_at(ui, slot(step), ic::QUEUE, 15.0, if app.show_queue { th().accent } else { th().muted }, "Cola (Q)").clicked() {
                actions.push(Action::ToggleQueue);
            }
            if crate::jam::available() {
                let (color, hint) = if app.jam.is_some() { (th().accent, "Tu Jam") } else { (th().muted, "Empezar un Jam") };
                if icon_at(ui, slot(step), ic::PEOPLE, 15.0, color, hint).clicked() {
                    actions.push(if app.jam.as_ref().is_some_and(|j| j.ready()) {
                        Action::ToggleQueue
                    } else {
                        Action::Dialog(Dialog::Jam { name: app.config.nick.clone(), code: String::new(), invited: false })
                    });
                }
            }
            let color = if app.config.eq_on && !app.is_exclusive() { th().accent } else { th().muted };
            let close = egui::PopupCloseBehavior::CloseOnClickOutside;
            icon_panel(ui, slot(step), ic::EQUALIZER, color, "Ecualizador", close, crate::settings::EQ_POPUP, |ui| crate::settings::equalizer_popup(app, ui));
            let color = if app.sleep.is_some() { th().accent } else { th().muted };
            icon_popup(ui, slot(step), ic::CLOCK, color, "Temporizador", |ui| sleep_menu(app, ui, actions));
        });
}

fn sleep_menu(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    ui.set_min_width(200.0);
    match app.sleep {
        Some(Sleep::At(t)) => {
            let left = t.saturating_duration_since(Instant::now()).as_secs() / 60 + 1;
            ui.label(muted(format!("Se pausará en {left} min")));
        }
        Some(Sleep::EndOfTrack) => {
            ui.label(muted("Se pausará al acabar"));
        }
        None => {
            ui.label(muted("Pausar la música en…"));
        }
    }
    let mut item = |ui: &mut Ui, label: String, s: Option<Sleep>| {
        if ui.button(label).clicked() {
            actions.push(Action::SetSleep(s));
            ui.close_menu();
        }
    };
    for m in [15u64, 30, 45, 60] {
        item(ui, format!("{m} minutos"), Some(Sleep::At(Instant::now() + Duration::from_secs(m * 60))));
    }
    item(ui, "Al acabar esta canción".into(), Some(Sleep::EndOfTrack));
    if app.sleep.is_some() {
        item(ui, "Apagar temporizador".into(), None);
    }
}

fn device_menu(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    ui.set_min_width(220.0);
    ui.label(muted("Reproducir en"));
    let Some(devices) = &app.devices else {
        ui.spinner();
        return;
    };
    if devices.is_empty() {
        ui.label("No hay dispositivos disponibles");
    }
    for d in devices {
        let here = d.name == app.config.device_name;
        let name = if here { "Este PC".to_owned() } else { d.name.clone() };
        let kind = match d.kind.as_str() {
            _ if here => "",
            "Smartphone" => " · móvil",
            "Speaker" => " · altavoz",
            "TV" => " · TV",
            "Computer" => " · ordenador",
            _ => "",
        };
        let label = RichText::new(format!("{name}{kind}")).color(if d.is_active { th().accent } else { th().text });
        if ui.button(label).clicked() {
            if let Some(id) = &d.id {
                actions.push(Action::Transfer(id.clone(), name));
            }
            ui.close_menu();
        }
    }
}

fn queue_panel(app: &MicroMusicApp, ctx: &egui::Context, actions: &mut Actions) {
    let top = if crate::frame::reserved(ctx) > 0.0 { 42.0 } else { 12.0 };
    // Entra y sale por la derecha, como la barra lateral. Mientras se mueve, el contenido ya
    // mide lo que medirá abierto.
    let t = ctx.animate_bool_with_time_and_easing(egui::Id::new("queue-slide"), app.show_queue, 0.28, egui::emath::easing::cubic_in_out);
    if t <= 0.0 {
        return;
    }
    let id = egui::Id::new("queue-wide");
    let (wide, was_open) = ctx.data(|d| d.get_temp::<(f32, bool)>(id)).unwrap_or((310.0, false));
    let open = t >= 1.0;
    let panel = egui::SidePanel::right("queue").resizable(open);
    let panel = if open && was_open { panel.default_width(wide).width_range(240.0..=440.0) } else { panel.exact_width((wide * t).max(1.0)) };
    let shown = panel
        .show_separator_line(open)
        .frame(egui::Frame::default().fill(th().sidebar))
        .show(ctx, |ui| {
            let full = ui.max_rect();
            ui.allocate_rect(full, Sense::hover());
            ui.set_clip_rect(full.intersect(ui.clip_rect()));
            let inside = Rect::from_min_size(full.min, vec2(if open { full.width() } else { wide }, full.height()));
            let inside = Rect::from_min_max(inside.min + vec2(12.0, top), inside.max - vec2(8.0, 0.0));
            let ui = &mut ui.new_child(UiBuilder::new().max_rect(inside));
            let jam = app.jam.as_ref().filter(|j| j.ready());
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.label(bold(if jam.is_some() { "Jam" } else { "Cola" }, 18.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, ic::CLOSE, 12.0, th().muted, "Cerrar cola").clicked() {
                        actions.push(Action::ToggleQueue);
                    }
                });
            });
            if let Some(j) = jam {
                return jam_panel(j, ui, actions);
            }
            let row = |ui: &mut Ui, uri: &str, name: &str, artists: &str, img: Option<&str>, color: Color32| {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 6.0, th().hover);
                }
                cover(ui, Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), Vec2::splat(38.0)), img, 4.0, ic::NOTE);
                let w = rect.width() - 58.0 - marks::width(uri, None);
                text(ui, pos2(rect.left() + 52.0, rect.top() + 7.0), name, 13.5, color, w);
                text(ui, pos2(rect.left() + 52.0, rect.top() + 26.0), artists, 12.0, th().muted, w);
                marks::paint(ui.painter(), pos2(rect.right() - 8.0, rect.center().y), uri, None, 1.0);
                resp.on_hover_cursor(CursorIcon::PointingHand)
            };
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if !app.now.title.is_empty() {
                    ui.label(muted("Sonando"));
                    row(ui, &app.now.uri, &app.now.title, &app.now.artists, app.now.cover.as_deref(), th().playing);
                    ui.add_space(12.0);
                }
                let next = if app.now.context_name.is_empty() { "A continuación".to_owned() } else { format!("A continuación · {}", app.now.context_name) };
                ui.add(egui::Label::new(muted(next)).truncate());
                if app.queue.is_empty() {
                    ui.add_space(6.0);
                    ui.label("La cola está vacía. Añade canciones con clic derecho.");
                }
                for (i, e) in app.queue.iter().enumerate() {
                    if row(ui, &e.uri, &e.name, &e.artists, e.cover.as_deref(), th().text).clicked() {
                        actions.push(Action::SkipTo(i));
                    }
                }
                if !app.previous.is_empty() {
                    ui.add_space(12.0);
                    ui.label(muted("Antes"));
                    for e in app.previous.iter().rev() {
                        if row(ui, &e.uri, &e.name, &e.artists, e.cover.as_deref(), th().muted).clicked() {
                            actions.push(Action::PlayOne(Track { uri: e.uri.clone(), ..Default::default() }));
                        }
                    }
                }
                ui.add_space(12.0);
            });
        });
    let wide = if open { shown.response.rect.width() } else { wide };
    ctx.data_mut(|d| d.insert_temp(id, (wide, open)));
}

fn mini_player(app: &mut MicroMusicApp, ctx: &egui::Context, actions: &mut Actions) {
    egui::CentralPanel::default().frame(egui::Frame::default().fill(th().sidebar).inner_margin(egui::Margin::same(10))).show(ctx, |ui| {
        let full = ui.max_rect();
        let img = Rect::from_min_size(full.min, Vec2::splat((full.height() - 4.0).min(118.0)));
        cover(ui, img, app.now.cover_large.as_deref(), 6.0, ic::NOTE);
        let left = img.right() + 12.0;
        now_titles(app, ui, pos2(left, full.top() + 22.0), full.right() - left, actions);
        if crate::frame::back_button(ui).clicked() {
            actions.push(Action::ToggleMini);
        }
        play_controls(app, ui, pos2((left + full.right()) / 2.0, full.top() + 84.0), actions);
        progress(app, ui, left - 8.0, full.right() + 4.0, full.bottom() - 5.0, actions);
    });
}

/// La misma vista mientras baja (o vuelve a subir), por encima de lo que hubiera.
fn now_sliding(app: &MicroMusicApp, ui: &Ui, slide: f32, actions: &mut Actions) {
    let inner = ui.available_rect_before_wrap();
    let area = inner.expand2(vec2(SIDE as f32, 0.0));
    let up = vec2(0.0, (slide - 1.0) * area.height());
    egui::Area::new(egui::Id::new("now-sliding")).order(egui::Order::Middle).fixed_pos(area.min).constrain(false).fade_in(false).show(ui.ctx(), |ui| {
        ui.set_clip_rect(area);
        ui.allocate_rect(area, Sense::click()); // que los clics no pasen a lo de debajo
        ui.painter().rect_filled(area.translate(up), 0.0, th().bg);
        ui.allocate_new_ui(UiBuilder::new().max_rect(inner.translate(up)), |ui| now_view(app, ui, actions));
    });
}

/// Vista grande de lo que suena: el disco girando y, debajo, sus datos. Todo centrado.
fn now_view(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let full = ui.available_rect_before_wrap();
    let dj = app.dj.at.filter(|_| app.dj.on).and_then(|i| app.dj.block_of(i)).map(|(b, _)| format!("Tu DJ · {}", app.dj.blocks[b].title));
    let words = 142.0 + if dj.is_some() { 21.0 } else { 0.0 };
    let radius = ((full.height() - words - 24.0) / 2.0).min(full.width() / 2.0 - 12.0) - vinyl::AROUND;
    let radius = radius.clamp(60.0, 250.0);
    let outer = radius + vinyl::AROUND;
    let top = full.center().y - (outer * 2.0 + words) / 2.0;
    let center = pos2(full.center().x, top + outer);

    let picture = app.now.cover_large.as_deref().and_then(|u| crate::covers::get(ui.ctx(), u, radius * 2.0));
    let peaks = app.plays_here().then(|| app.audio.levels());
    let motion = vinyl::advance(ui, app.now.playing, peaks);
    crate::aurora::show(ui, full.expand2(vec2(SIDE as f32, 0.0)), &motion);
    vinyl::show(ui, center, radius, picture, &motion, peaks.is_some());

    let quality = match app.now.quality.as_str() {
        "lossless" => "Sin pérdida",
        "low" => "Calidad baja",
        _ => "",
    };
    let album = [app.now.album.as_str(), quality].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    let title = if app.now.title.is_empty() { "Nada sonando" } else { &app.now.title };
    let bold = FontId::new(26.0, FontFamily::Name("bold".into()));
    let mut y = center.y + outer + 12.0;
    let lines = [
        (title, bold, th().text, 36.0),
        (&app.now.artists, FontId::proportional(16.0), th().muted, 24.0),
        (&album, FontId::proportional(13.0), th().muted, 21.0),
        (dj.as_deref().unwrap_or(""), FontId::proportional(13.0), th().playing, 21.0),
    ];
    for (words, font, color, height) in lines {
        if !words.is_empty() {
            text_centered(ui, pos2(center.x, y), words, font, color, full.width() - 40.0);
            y += height;
        }
    }
    heart(ui, Rect::from_center_size(pos2(center.x, y + 24.0), Vec2::splat(40.0)), app, &app.now.uri, 22.0, false, actions);
}

fn toast(app: &MicroMusicApp, ctx: &egui::Context) {
    let Some((msg, is_error, _)) = &app.toast else { return };
    let y = if app.mini { -8.0 } else { -102.0 };
    egui::Area::new(egui::Id::new("toast")).anchor(Align2::CENTER_BOTTOM, vec2(0.0, y)).order(egui::Order::Tooltip).interactable(false).show(ctx, |ui| {
        egui::Frame::default()
            .fill(if *is_error { DANGER } else { th().selected })
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(14, 8))
            .show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.label(RichText::new(msg).color(if *is_error { Color32::WHITE } else { th().text }));
            });
    });
}

fn dialog(app: &mut MicroMusicApp, ctx: &egui::Context, actions: &mut Actions) {
    let (picking, fused) = (app.picking, app.config.fused);
    let youtube = |uri: &str| owner(uri) == Service::Youtube;
    let entering = app.jam.as_ref().is_some_and(|j| !j.ready());
    let leaving = app.jam.is_some() && !entering;
    let Some(d) = &mut app.dialog else { return };
    let modal = egui::Modal::new(egui::Id::new("dialog")).frame(modal_frame(ctx)).show(ctx, |ui| match d {
        Dialog::Playlist(f) => playlist_form(f, picking, fused, ui, actions),
        Dialog::DeletePlaylist { uri, name } => {
            ui.set_width(400.0);
            modal_title(ui, &format!("¿Eliminar «{name}»?"), actions);
            ui.add_space(4.0);
            ui.label(muted(if youtube(uri) {
                "Se borrará de YouTube Music. No se puede recuperar."
            } else {
                "Se quitará de tu biblioteca. Spotify permite recuperarla desde su web durante 90 días."
            }));
            ui.add_space(18.0);
            danger_buttons(ui, "Eliminar", Action::DeletePlaylist(uri.clone()), actions);
        }
        Dialog::ClearStats => {
            ui.set_width(400.0);
            modal_title(ui, "¿Borrar tus estadísticas?", actions);
            ui.add_space(4.0);
            ui.label(muted("Se borra todo lo contado y se deja de contar. No se puede recuperar."));
            ui.add_space(18.0);
            danger_buttons(ui, "Borrar", Action::ClearStats, actions);
        }
        Dialog::Folder { at, name, .. } => {
            ui.set_width(400.0);
            modal_title(ui, if at.is_some() { "Cambiar nombre" } else { "Nueva carpeta" }, actions);
            ui.add_space(10.0);
            let edit = ui.add(
                egui::TextEdit::singleline(name).hint_text("Nombre").char_limit(60).font(FontId::proportional(15.0)).desired_width(f32::INFINITY).margin(vec2(12.0, 9.0)),
            );
            if ui.memory(|m| m.focused().is_none()) {
                edit.request_focus();
            }
            let ok = !name.trim().is_empty();
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(18.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if at.is_some() { "Guardar" } else { "Crear" };
                let clicked = ui.add_enabled_ui(ok, |ui| primary_button(ui, label).clicked()).inner;
                if ok && (clicked || enter) {
                    actions.push(Action::SubmitFolder);
                }
                quiet_button(ui, "Cancelar", actions);
            });
        }
        Dialog::Jam { name, code, invited } => {
            ui.set_width(400.0);
            modal_title(ui, if *invited { "Te invitaron a un Jam" } else { "Jam" }, actions);
            ui.label(muted("Escucha lo mismo que tus amigos a la vez, cada uno desde su cuenta. Los demás ven tu apodo, tu servicio y las canciones que pones."));
            if leaving {
                ui.add_space(8.0);
                ui.label("Al unirte, saldrás del Jam en el que estás.");
            }
            ui.add_space(14.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            let field = |ui: &mut Ui, label: &str, value: &mut String, max: usize| {
                ui.label(muted(label).size(12.5));
                let r = ui.add(egui::TextEdit::singleline(value).char_limit(max).font(FontId::proportional(15.0)).desired_width(f32::INFINITY).margin(vec2(12.0, 9.0)));
                ui.add_space(6.0);
                r
            };
            let first = field(ui, "Tu apodo", name, 24);
            let second = field(ui, if *invited { "Código" } else { "Código, si te invitaron" }, code, 6);
            if ui.memory(|m| m.focused().is_none()) && !entering {
                if name.is_empty() { &first } else { &second }.request_focus();
            }
            let enter = (first.lost_focus() || second.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
            let joining = !code.trim().is_empty();
            let ok = !name.trim().is_empty() && !entering && (!joining || code.trim().len() == 6);
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if joining { "Unirme" } else { "Crear Jam" };
                let clicked = ui.add_enabled_ui(ok, |ui| primary_button(ui, label).clicked()).inner;
                if ok && (clicked || enter) {
                    actions.push(Action::EnterJam(code.clone(), name.clone()));
                }
                quiet_button(ui, "Cancelar", actions);
                if entering {
                    ui.spinner();
                }
            });
        }
        Dialog::Choose(d) => {
            ui.set_width(460.0);
            modal_title(ui, "¿Cuál es?", actions);
            ui.label(muted(format!("No está claro cuál es «{}» en {}. Elige la que va a «{}».", d.song, owner(&d.id).name(), d.name)));
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            for t in &d.options {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &t.name));
                if resp.hovered() || resp.has_focus() {
                    ui.painter().rect_filled(r, 6.0, th().hover);
                }
                cover(ui, Rect::from_center_size(pos2(r.left() + 26.0, r.center().y), Vec2::splat(40.0)), t.cover(64).as_deref(), 4.0, ic::NOTE);
                let w = r.width() - 116.0;
                text(ui, pos2(r.left() + 56.0, r.top() + 7.0), &t.name, 14.5, th().text, w);
                text(ui, pos2(r.left() + 56.0, r.top() + 28.0), &api::artist_names(&t.artists), 12.5, th().muted, w);
                ui.painter().text(pos2(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, fmt_ms(t.duration_ms), FontId::proportional(13.0), th().muted);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    actions.push(Action::AddTo { id: d.id.clone(), name: d.name.clone(), uri: t.uri.clone() });
                    actions.push(Action::CloseDialog);
                }
            }
        }
        Dialog::News(list) => news_list(list, ui, actions),
    });
    if modal.backdrop_response.clicked() && !picking {
        actions.push(Action::CloseDialog);
    }
}

/// Confirmar algo que borra, o echarse atrás.
fn danger_buttons(ui: &mut Ui, label: &str, action: Action, actions: &mut Actions) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui.add(egui::Button::new(bold(label, 14.0).color(Color32::WHITE)).fill(DANGER).corner_radius(17).min_size(vec2(0.0, 34.0))).clicked() {
            actions.push(action);
        }
        quiet_button(ui, "Cancelar", actions);
    });
}

/// Cada novedad con el icono que hay que buscar en la app.
fn news_list(list: &[&crate::news::New], ui: &mut Ui, actions: &mut Actions) {
    ui.set_width(440.0);
    modal_title(ui, "Novedades", actions);
    ui.label(muted(format!("MicroMusic {}", crate::release::current())));
    ui.add_space(14.0);
    let height = ui.ctx().screen_rect().height() - 250.0;
    ScrollArea::vertical().max_height(height).drag_to_scroll(false).show(ui, |ui| {
        for n in list {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(42.0), Sense::hover());
                ui.painter().rect_filled(r, 10.0, th().selected);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, n.icon, icon_font(18.0), th().text);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.set_width(ui.available_width() - 10.0);
                    ui.label(bold(n.title, 15.0));
                    ui.label(n.what);
                    ui.label(muted(n.how));
                });
            });
            ui.add_space(14.0);
        }
    });
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if primary_button(ui, "Entendido").clicked() {
            actions.push(Action::CloseDialog);
        }
    });
}

fn modal_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::popup(&ctx.style()).inner_margin(24).corner_radius(14)
}

const PERSON_H: f32 = 30.0;

/// Alguien del Jam, con el icono de donde escucha a la derecha.
fn person(ui: &mut Ui, m: &crate::jam::Member, me: bool) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), PERSON_H), Sense::hover());
    let mut x = r.right() - 8.0 - marks::SIZE / 2.0;
    for s in m.on.iter().rev() {
        marks::service(ui.painter(), pos2(x, r.center().y), *s, 1.0);
        x -= marks::SIZE + 5.0;
    }
    let role = match (me, m.host) {
        (true, true) => " (tú, manda)",
        (true, _) => " (tú)",
        (_, true) => " (manda)",
        _ => "",
    };
    let name = format!("{}{role}", m.name);
    text(ui, pos2(r.left(), r.center().y - 9.0), &name, 14.0, th().text, x + marks::SIZE / 2.0 - r.left() - 4.0);
    let on: Vec<&str> = m.on.iter().map(|s| s.name()).collect();
    if !on.is_empty() {
        resp.on_hover_text(format!("{} escucha en {}", m.name, on.join(" y ")));
    }
}

/// El Jam, en el sitio de la cola: quién está y qué suena.
fn jam_panel(j: &Jam, ui: &mut Ui, actions: &mut Actions) {
    let host = j.is_host();
    ui.horizontal(|ui| {
        ui.set_min_height(32.0);
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(muted("Código"));
        ui.label(bold(&j.code, 18.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            if ui.button("Salir").clicked() {
                actions.push(Action::LeaveJam);
            }
        });
    });
    ui.add_space(4.0);
    let invite = egui::Button::new("Copiar enlace de invitación").min_size(vec2(ui.available_width() - 8.0, 32.0));
    if ui.add(invite).on_hover_cursor(CursorIcon::PointingHand).clicked() {
        actions.push(Action::Copy(j.link()));
    }
    ui.add_space(8.0);
    if !j.live {
        ui.label(muted("Sin conexión. Volviendo a entrar…"));
    }
    ui.label(muted(format!("Personas ({})", j.members.len())));
    // Con mucha gente se desplaza, para dejar sitio a la cola.
    ScrollArea::vertical().id_salt("jam-gente").max_height(PERSON_H * 5.5).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for m in &j.members {
            person(ui, m, m.id == j.me);
        }
    });
    ui.add_space(10.0);
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if j.songs.is_empty() {
            ui.label("Pon una canción para empezar.");
        }
        for (i, s) in j.songs.iter().enumerate().skip(j.at) {
            if i == j.at || i == j.at + 1 {
                ui.add_space(if i == j.at { 0.0 } else { 12.0 });
                ui.label(muted(if i == j.at { "Sonando" } else { "A continuación" }));
            }
            let go = host && i != j.at;
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), if go { Sense::click() } else { Sense::hover() });
            let over = ui.rect_contains_pointer(rect);
            if over {
                ui.painter().rect_filled(rect, 6.0, th().hover);
            }
            let missing = j.mine.get(&s.uri) == Some(&Mine::Missing);
            cover(ui, Rect::from_center_size(pos2(rect.left() + 24.0, rect.center().y), Vec2::splat(38.0)), s.cover.as_deref(), 4.0, ic::NOTE);
            let removable = over && i != j.at && (host || s.owner == j.me);
            let w = rect.width() - 58.0 - if removable { 34.0 } else { 0.0 };
            let color = if missing { th().muted } else if i == j.at { th().playing } else { th().text };
            text(ui, pos2(rect.left() + 52.0, rect.top() + 7.0), &s.title, 13.5, color, w);
            let who = if s.owner == j.me { "Tú" } else { &s.by };
            let detail = if missing { "No está en tu servicio".to_owned() } else { format!("{} · {who}", s.artists) };
            text(ui, pos2(rect.left() + 52.0, rect.top() + 26.0), &detail, 12.0, th().muted, w);
            if removable && icon_at(ui, Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), Vec2::splat(28.0)), ic::CLOSE, 11.0, th().muted, "Quitar").clicked() {
                actions.push(Action::JamDrop(s.id));
            } else if go && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                actions.push(Action::JamGo(s.id));
            }
        }
        ui.add_space(12.0);
    });
}

/// Título con la ✕ de cerrar a la derecha.
fn modal_title(ui: &mut Ui, title: &str, actions: &mut Actions) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    text_bold(ui, r.min, title, 21.0, th().text, r.width() - 44.0);
    if icon_at(ui, Rect::from_center_size(pos2(r.right() - 12.0, r.top() + 13.0), Vec2::splat(30.0)), ic::CLOSE, 12.0, th().muted, "Cerrar (Esc)").clicked() {
        actions.push(Action::CloseDialog);
    }
}

fn quiet_button(ui: &mut Ui, label: &str, actions: &mut Actions) {
    let b = egui::Button::new(label).fill(Color32::TRANSPARENT).corner_radius(17).min_size(vec2(0.0, 34.0));
    if ui.add(b).on_hover_cursor(CursorIcon::PointingHand).clicked() {
        actions.push(Action::CloseDialog);
    }
}

/// Interruptor con su nombre a la izquierda y, si hace falta, una aclaración; toda la fila se
/// puede pulsar. `true` si acaba de cambiar.
pub(crate) fn switch_row(ui: &mut Ui, on: &mut bool, title: &str, detail: &str) -> bool {
    let h = if detail.is_empty() { 30.0 } else { 40.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *on, title));
    text(ui, r.min + vec2(0.0, if detail.is_empty() { 6.0 } else { 0.0 }), title, 14.0, th().text, r.width() - 60.0);
    text(ui, r.min + vec2(0.0, 20.0), detail, 12.0, th().muted, r.width() - 60.0);
    let t = ui.ctx().animate_bool(resp.id, *on);
    let track = Rect::from_center_size(pos2(r.right() - 21.0, r.center().y), vec2(40.0, 22.0));
    ui.painter().rect_filled(track, 11.0, th().selected.lerp_to_gamma(th().accent, t));
    let x = egui::lerp(track.left() + 11.0..=track.right() - 11.0, t);
    ui.painter().circle_filled(pos2(x, track.center().y), 8.0, if t > 0.5 { th().on_accent } else { th().text });
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Crear o editar una playlist: la portada a la izquierda y los datos a la derecha.
fn playlist_form(f: &mut PlaylistForm, picking: bool, fused: bool, ui: &mut Ui, actions: &mut Actions) {
    const SIDE: f32 = 196.0;
    const MAX_NAME: usize = 100;
    ui.set_width(580.0);
    modal_title(ui, if f.id.is_some() { "Editar playlist" } else { "Nueva playlist" }, actions);
    ui.add_space(12.0);
    if fused && f.id.is_none() {
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(muted("Crear en"));
            for s in [Service::Spotify, Service::Youtube] {
                if marks::choice(ui, s, f.on == s) {
                    f.on = s;
                }
            }
        });
        ui.add_space(14.0);
    }
    let youtube = f.on == Service::Youtube;
    // También se puede soltar un archivo en la ventana.
    if let Some(p) = ui.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())) {
        actions.push(Action::PickPicture(Some(p)));
    }
    let mut enter = false;
    let picture = |ui: &mut Ui, f: &PlaylistForm, actions: &mut Actions| {
        let (r, resp) = ui.allocate_exact_size(Vec2::splat(SIDE), Sense::click());
        match &f.picture {
            Some((_, tex)) => egui::Image::new((tex.id(), r.size())).corner_radius(10).paint_at(ui, r),
            None if f.image.is_some() => cover(ui, r, f.image.as_deref(), 10.0, ic::NOTE),
            None => {
                ui.painter().rect_filled(r, 10.0, th().field);
                ui.painter().rect_stroke(r, 10.0, Stroke::new(1.0_f32, th().selected), egui::StrokeKind::Inside);
            }
        }
        let empty = f.picture.is_none() && f.image.is_none();
        let dropping = ui.input(|i| !i.raw.hovered_files.is_empty());
        let hot = resp.hovered() || dropping || picking;
        if empty || hot {
            let color = if empty { if hot { th().text } else { th().muted } } else { Color32::WHITE };
            if !empty {
                ui.painter().rect_filled(r, 10.0, Color32::from_black_alpha(150));
            }
            let label = if picking { "Abriendo…" } else if dropping { "Suéltala aquí" } else if empty { "Añadir imagen" } else { "Cambiar imagen" };
            ui.painter().text(r.center() - vec2(0.0, 14.0), Align2::CENTER_CENTER, ic::PICTURE, icon_font(34.0), color);
            ui.painter().text(r.center() + vec2(0.0, 24.0), Align2::CENTER_CENTER, label, FontId::proportional(14.0), color);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !picking {
            actions.push(Action::PickPicture(None));
        }
        ui.add_space(12.0);
    };
    ui.horizontal_top(|ui| {
        picture(ui, f, actions);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(muted("Nombre").size(12.5));
            let first = ui.add(
                egui::TextEdit::singleline(&mut f.name).char_limit(MAX_NAME).font(FontId::proportional(15.0)).desired_width(f32::INFINITY).margin(vec2(12.0, 9.0)),
            );
            if ui.memory(|m| m.focused().is_none()) {
                first.request_focus();
            }
            enter = first.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(4.0);
            ui.label(muted("Descripción (opcional)").size(12.5));
            ui.add(egui::TextEdit::multiline(&mut f.description).char_limit(300).desired_rows(6).desired_width(f32::INFINITY).margin(vec2(12.0, 9.0)));
        });
    });
    ui.add_space(16.0);
    if youtube {
        switch_row(ui, &mut f.public, "Pública", "Cualquiera podrá encontrarla en YouTube.");
    } else {
        switch_row(ui, &mut f.public, "Visible en tu perfil", "Cualquiera que vea tu perfil de Spotify podrá encontrarla.");
    }
    ui.add_space(16.0);
    let ok = !f.name.trim().is_empty();
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let label = if f.id.is_some() { "Guardar" } else { "Crear" };
        let clicked = ui.add_enabled_ui(ok, |ui| primary_button(ui, label).clicked()).inner;
        if ok && (clicked || enter) {
            actions.push(Action::SubmitPlaylist);
        }
        quiet_button(ui, "Cancelar", actions);
    });
}

/// Aviso de versión nueva: actualizar es un solo clic.
fn update_dialog(update: &Update, ctx: &egui::Context, actions: &mut Actions) {
    let (r, progress, error) = match update {
        Update::None => return,
        Update::Available(r) => (r, None, None),
        Update::Downloading(r, p) => (r, Some(p.load(Ordering::Relaxed) as f32 / 1000.0), None),
        Update::Failed(r, e) => (r, None, Some(e)),
    };
    let frame = egui::Frame::popup(&ctx.style()).inner_margin(18);
    let modal = egui::Modal::new(egui::Id::new("update")).frame(frame).show(ctx, |ui| {
        ui.set_width(400.0);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
            logo(ui, rect);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.label(bold("Hay una versión nueva", 20.0));
                ui.label(muted(format!("MicroMusic {} · tienes la {}", r.version, crate::release::current())));
            });
        });
        ui.add_space(8.0);
        if let Some(p) = progress {
            ui.label(if p < 1.0 { "Descargando…" } else { "Instalando…" });
            ui.add(egui::ProgressBar::new(p).desired_height(8.0).fill(th().accent));
            ui.label(muted("MicroMusic se cerrará y volverá a abrirse solo."));
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        for n in &r.news {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new("•").color(th().accent));
                ui.add(egui::Label::new(n).wrap());
            });
        }
        ui.add_space(6.0);
        match error {
            Some(e) => ui.label(RichText::new(e).color(th().playing)),
            None if crate::release::installed() => ui.label(muted("La música se parará unos segundos y la app volverá a abrirse sola.")),
            None => ui.label(muted("Esta copia no se instaló con el instalador: te llevamos a la página de descarga.")),
        };
        ui.add_space(8.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if error.is_some() { "Reintentar" } else { "Actualizar ahora" };
            if primary_button(ui, label).clicked() {
                actions.push(Action::InstallUpdate);
            }
            if ui.button("Más tarde").clicked() {
                actions.push(Action::ShowUpdate(false));
            }
        });
    });
    if progress.is_none() && modal.should_close() {
        actions.push(Action::ShowUpdate(false));
    }
}

// ───────────────────────────── Vistas centrales ─────────────────────────────

const REVEAL: f64 = 0.45;

/// Al terminar una carga (`ready` pasa a ser verdad) descubre `area` con un fundido en
/// diagonal, de arriba a la izquierda hacia abajo a la derecha. Se llama en cada frame,
/// después de dibujar: lo que hace es tapar con `fill` lo que aún no toca ver.
pub(crate) fn reveal(ui: &Ui, key: &str, area: Rect, ready: bool, fill: Color32) {
    #[derive(Clone, Copy)]
    enum Step {
        Waiting,
        Since(f64),
    }
    let id = egui::Id::new(("reveal", key));
    let now = ui.input(|i| i.time);
    if !ready {
        return ui.data_mut(|d| d.insert_temp(id, Step::Waiting));
    }
    let start = match ui.data(|d| d.get_temp::<Step>(id)) {
        None => return, // ya estaba cargado
        Some(Step::Since(t)) => t,
        Some(Step::Waiting) => {
            ui.data_mut(|d| d.insert_temp(id, Step::Since(now)));
            now
        }
    };
    let t = ((now - start) / REVEAL) as f32;
    if t >= 1.0 {
        return ui.data_mut(|d| d.remove::<Step>(id));
    }
    const N: usize = 16;
    let mut mesh = egui::Mesh::default();
    for y in 0..=N {
        for x in 0..=N {
            let (u, v) = (x as f32 / N as f32, y as f32 / N as f32);
            mesh.colored_vertex(area.lerp_inside(vec2(u, v)), fill.gamma_multiply(1.0 - reveal_alpha(t, (u + v) / 2.0)));
        }
    }
    for y in 0..N as u32 {
        for x in 0..N as u32 {
            let (a, w) = (y * (N as u32 + 1) + x, N as u32 + 1);
            mesh.add_triangle(a, a + 1, a + w);
            mesh.add_triangle(a + 1, a + w + 1, a + w);
        }
    }
    ui.painter().add(mesh);
    ui.ctx().request_repaint();
}

/// Visibilidad (0 a 1) en el momento `t` de un punto a distancia `d` por la diagonal.
fn reveal_alpha(t: f32, d: f32) -> f32 {
    const SOFT: f32 = 0.7;
    let x = ((t * (1.0 + SOFT) - d) / SOFT).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn dj_view(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let dj = &app.dj;
    let playing = dj.at.filter(|_| dj.on).and_then(|i| dj.block_of(i)).map(|b| b.0);
    let area = ui.available_rect_before_wrap();
    let waiting = dj.blocks.is_empty() && dj.error.is_none();
    ScrollArea::vertical().id_salt("dj").auto_shrink([false, false]).drag_to_scroll(false).show(ui, |ui| {
        ui.label(bold("Tu DJ", 28.0));
        let line = match playing {
            Some(b) => format!("Suena: {}", dj.blocks[b].title),
            None if waiting => "Preparando la mezcla. La primera vez tarda unos segundos…".into(),
            None => "Mezcla tu música con artistas parecidos.".into(),
        };
        ui.label(muted(line));
        if let (Some(e), true) = (&dj.error, dj.blocks.is_empty()) {
            if skeleton::error(ui, e) {
                actions.push(Action::RemixDj);
            }
            return;
        }
        ui.add_space(8.0);
        if waiting {
            return skeleton::dj(ui);
        }
        ui.horizontal(|ui| {
            if playing.is_none() {
                if primary_button(ui, "Reproducir").clicked() {
                    actions.push(Action::PlayDj);
                }
            } else if primary_button(ui, "Siguiente bloque").clicked() {
                actions.push(Action::NextDjBlock);
            }
            let again = egui::Button::new(if dj.loading { "Preparando más…" } else { "Mezclar de nuevo" }).corner_radius(17).min_size(vec2(0.0, 34.0));
            if ui.add_enabled(!dj.loading, again).clicked() {
                actions.push(Action::RemixDj);
            }
        });
        let o = RowOpts { src: ListSrc::Dj, show_cover: true, show_album: true, editable: false, reorder: false };
        let mut pos = 0;
        for (i, b) in dj.blocks.iter().enumerate() {
            ui.add_space(16.0);
            ui.label(bold(&b.title, 20.0).color(if playing == Some(i) { th().playing } else { th().text }));
            ui.add_space(2.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for t in &b.tracks {
                    track_row(app, ui, pos, t, o, actions);
                    pos += 1;
                }
            });
        }
        ui.add_space(20.0);
    });
    reveal(ui, "dj", area, !waiting, th().bg);
}

fn content_view(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let (area, ready) = (ui.available_rect_before_wrap(), !matches!(app.content, Content::None));
    draw_content(app, ui, actions);
    reveal(ui, "content", area, ready, th().bg);
}

fn draw_content(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    match &app.content {
        Content::None => skeleton::view(app, ui),
        Content::Failed(e) => {
            if skeleton::error(ui, e) {
                actions.push(Action::Reload);
            }
        }
        Content::Home { .. } => home_view(app, ui, actions),
        Content::Artist { artist, popular, albums } => artist_view(app, ui, artist, popular, albums, actions),
        Content::Tracks(_) => tracks_view(app, ui, actions),
        // Tiene su propia pantalla.
        Content::Profile { .. } => {}
    }
}

/// Columnas y ancho de los accesos rápidos de Inicio.
pub(crate) fn tile_grid(ui: &Ui) -> (usize, f32) {
    let cols = ((ui.available_width() / 260.0) as usize).clamp(2, 4);
    (cols, (ui.available_width() - 14.0 - 8.0 * (cols as f32 - 1.0)) / cols as f32)
}

fn home_view(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let Content::Home { recent, top_tracks, top_artists, mixes } = &app.content else { return };
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // Accesos rápidos a la biblioteca, que puede llegar después que el resto.
        if !app.library_loaded && app.library_error.is_none() {
            skeleton::tiles(ui);
        }
        let (cols, w) = tile_grid(ui);
        for chunk in app.library.iter().take(cols * 2).collect::<Vec<_>>().chunks(cols) {
            ui.horizontal(|ui| {
                for it in chunk {
                    let (rect, resp) = ui.allocate_exact_size(vec2(w, 58.0), Sense::click());
                    let hovered = ui.rect_contains_pointer(rect);
                    let playable = it.filter != LibFilter::Shows;
                    ui.painter().rect_filled(rect, 6.0, if hovered { th().selected } else { th().field });
                    // Al pasar por encima deja su sitio al botón.
                    let mark = if hovered && playable { 0.0 } else { marks::width(&it.uri, None) };
                    if mark > 0.0 {
                        marks::paint(ui.painter(), pos2(rect.right() - 12.0, rect.center().y), &it.uri, None, 1.0);
                    }
                    cover(ui, Rect::from_min_size(rect.min, Vec2::splat(58.0)), it.image.as_deref(), 6.0, crate::nav::lib_icon(it.filter));
                    let playing = it.uri == app.now.context_uri;
                    text_bold(ui, pos2(rect.left() + 68.0, rect.center().y - 10.0), &it.title, 13.5, if playing { th().playing } else { th().text }, w - 76.0 - if hovered { 40.0 } else { mark });
                    if hovered && it.filter != LibFilter::Shows {
                        let r = Rect::from_center_size(pos2(rect.right() - 26.0, rect.center().y), Vec2::splat(34.0));
                        let (icon, tip) = if playing && app.now.playing { (ic::PAUSE, "Pausa") } else { (ic::PLAY, "Reproducir") };
                        if play_circle(ui, r, icon, tip).clicked() {
                            actions.push(if playing { Action::Ctl(Ctl::TogglePlay) } else { Action::PlayContext(it.uri.clone(), false) });
                        }
                    }
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        actions.extend(nav(&it.uri));
                    }
                }
            });
        }
        if !recent.is_empty() {
            section(ui, "Escuchado hace poco");
            shelf(ui, "recent", |ui| {
                for t in recent.iter().take(20) {
                    let artists = api::artist_names(&t.artists);
                    card(
                        ui,
                        Card {
                            title: &t.name,
                            subtitle: &artists,
                            image: t.cover(160),
                            round: false,
                            icon: ic::NOTE,
                            play: Some(Action::PlayOne(t.clone())),
                            open: t.album.as_ref().and_then(|a| nav(&a.uri)),
                            uri: &t.uri,
                            twin: t.twin.as_deref(),
                        },
                        actions,
                    );
                }
            });
        }
        if !top_artists.is_empty() {
            section(ui, if app.youtube() { "Artistas que has escuchado hace poco" } else { "Tus artistas del último mes" });
            shelf(ui, "top-artists", |ui| top_artists.iter().take(20).for_each(|a| artist_card(ui, a, actions)));
        }
        if !mixes.is_empty() {
            section(ui, "Playlists para ti");
            shelf(ui, "mixes", |ui| mixes.iter().take(20).for_each(|p| playlist_card(ui, p, actions)));
        }
        if !top_tracks.is_empty() {
            section(ui, "Tus canciones del último mes");
            let o = RowOpts { src: ListSrc::HomeTop, show_cover: true, show_album: true, editable: false, reorder: false };
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, t) in top_tracks.iter().take(5).enumerate() {
                track_row(app, ui, i, t, o, actions);
            }
        }
        ui.add_space(20.0);
    });
}

fn artist_view(app: &MicroMusicApp, ui: &mut Ui, artist: &Artist, popular: &[Track], albums: &[AlbumRef], actions: &mut Actions) {
    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(160.0), Sense::hover());
            cover(ui, r, api::pick_image(&artist.images, 200).as_deref(), 80.0, ic::PERSON);
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.add_space(36.0);
                ui.label(bold(&artist.name, 34.0));
                ui.horizontal(|ui| {
                    marks::beside(ui, &artist.uri);
                    if primary_button(ui, "Reproducir").clicked() {
                        actions.push(Action::PlayContext(artist.uri.clone(), false));
                    }
                    save_button(app, ui, &artist.uri, "Seguir", "Siguiendo", actions);
                    more_link(ui, &artist.uri, actions);
                });
            });
        });
        if !popular.is_empty() {
            section(ui, "Destacadas");
            let o = RowOpts { src: ListSrc::Popular, show_cover: true, show_album: true, editable: false, reorder: false };
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, t) in popular.iter().enumerate() {
                    track_row(app, ui, i, t, o, actions);
                }
            });
        }
        for (title, kind) in [("Álbumes", "album"), ("Sencillos y EP", "single"), ("Recopilatorios", "compilation")] {
            let group: Vec<&AlbumRef> = albums.iter().filter(|a| a.album_type.as_deref().unwrap_or("album") == kind).collect();
            if !group.is_empty() {
                section(ui, title);
                card_grid(ui, |ui| group.iter().for_each(|a| album_card(ui, a, true, actions)));
            }
        }
        ui.add_space(20.0);
    });
}

fn save_button(app: &MicroMusicApp, ui: &mut Ui, uri: &str, off: &str, on: &str, actions: &mut Actions) {
    let saved = match app.saved.get(uri) {
        Some(s) => *s,
        None => {
            app.want_saved.borrow_mut().insert(uri.to_owned());
            false
        }
    };
    let color = if saved { th().accent } else { th().text };
    let b = egui::Button::new(RichText::new(if saved { on } else { off }).color(color)).corner_radius(17).min_size(vec2(0.0, 34.0));
    if ui.add(b).on_hover_cursor(CursorIcon::PointingHand).clicked() {
        actions.push(Action::Save(uri.to_owned(), !saved));
    }
}

fn more_link(ui: &mut Ui, uri: &str, actions: &mut Actions) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
    icon_menu(ui, r, ic::MORE, 16.0, th().muted, |ui| link_menu(ui, uri, actions));
}

fn tracks_view(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    // Un solo desplazamiento para cabecera y lista; solo se dibujan las filas visibles.
    let visible = app.visible_tracks().to_vec();
    ScrollArea::vertical().id_salt("tracks").auto_shrink([false, false]).drag_to_scroll(false).show_viewport(ui, |ui, view| {
        let top = ui.cursor().top();
        tracks_header(app, ui, visible.len(), actions);
        let Content::Tracks(list) = &app.content else { return };
        let (editable, owned) = match &list.kind {
            ListKind::Playlist { editable, owned, .. } => (*editable, *owned),
            _ => (false, false),
        };
        let o = RowOpts {
            src: ListSrc::Content,
            show_cover: list.kind != ListKind::Album,
            show_album: list.show_album,
            editable,
            reorder: owned && app.filter.is_empty() && app.sort == Sort::Default && !app.loading,
        };
        let body = Rect::from_min_max(ui.cursor().min, pos2(ui.clip_rect().right(), ui.clip_rect().bottom().max(ui.cursor().top())));
        let waiting = list.tracks.is_empty() && app.loading;
        if list.tracks.is_empty() {
            reveal(ui, "rows", body, !waiting, th().bg);
            if app.loading {
                skeleton::list_body(ui, o.show_cover, o.show_album);
            } else if list.note.is_none() {
                ui.label(muted("Aquí aún no hay nada."));
            }
            return;
        }
        track_header(app, ui, o);
        let Content::Tracks(list) = &app.content else { return };
        ui.spacing_mut().item_spacing.y = 0.0;
        let start_y = ui.cursor().top() - top;
        let first = (((view.min.y - start_y) / ROW_H).floor().max(0.0) as usize).min(visible.len());
        let last = (((view.max.y - start_y) / ROW_H).ceil().max(0.0) as usize + 1).clamp(first, visible.len());
        ui.add_space(first as f32 * ROW_H);
        for pos in first..last {
            if let Some(t) = list.tracks.get(visible[pos]) {
                track_row(app, ui, pos, t, o, actions);
            }
        }
        ui.add_space((visible.len() - last) as f32 * ROW_H);
        if app.loading && app.filter.is_empty() {
            skeleton::rows(ui, Some(3), o.show_cover, o.show_album);
        }
        reveal(ui, "rows", body, true, th().bg);
        ui.add_space(20.0);
    });
}

fn tracks_header(app: &mut MicroMusicApp, ui: &mut Ui, shown: usize, actions: &mut Actions) {
    let Content::Tracks(list) = &app.content else { return };
    let mut filter = std::mem::take(&mut app.filter);
    let plain = filter.is_empty() && app.sort == Sort::Default;
    let mut search = |ui: &mut Ui, w: f32| {
        ui.add(egui::TextEdit::singleline(&mut filter).hint_text("Buscar en esta lista").desired_width(w).margin(vec2(10.0, 6.0)));
        if !filter.is_empty() {
            ui.label(muted(format!("{shown} resultados")));
        }
    };
    let mut placed = list.tracks.is_empty();
    ui.horizontal(|ui| {
        if list.image.is_some() {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(160.0), Sense::hover());
            cover(ui, r, list.image.as_deref(), 8.0, ic::NOTE);
            ui.add_space(10.0);
        }
        ui.vertical(|ui| {
            ui.add_space(if list.image.is_some() { 14.0 } else { 0.0 });
            ui.add(egui::Label::new(bold(&list.title, 30.0)).truncate());
            let mut sub = list.subtitle.clone();
            let n = list.total.map_or(list.tracks.len(), |t| t as usize).max(list.tracks.len());
            if n > 0 && !matches!(list.kind, ListKind::Album) && app.view != View::Episodes {
                let what = if list.kind == ListKind::Show { "episodios" } else { "canciones" };
                sub = [sub, format!("{n} {what}")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            }
            ui.horizontal(|ui| {
                marks::beside(ui, list.context_uri.as_deref().unwrap_or(""));
                ui.label(muted(sub));
            });
            if !list.description.is_empty() {
                let short: String = list.description.chars().take(220).collect();
                ui.label(muted(short).size(13.0)).on_hover_text(&list.description);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let playable = !list.tracks.is_empty() || list.note.is_some();
                if playable && primary_button(ui, "Reproducir").clicked() {
                    actions.push(if plain { Action::PlayList(false) } else { Action::PlayAt(ListSrc::Content, 0) });
                }
                if playable && list.kind != ListKind::Show && icon_button(ui, ic::SHUFFLE, 17.0, th().muted, "Reproducir en aleatorio").clicked() {
                    actions.push(Action::PlayList(true));
                }
                let uri = list.context_uri.clone().unwrap_or_default();
                match &list.kind {
                    ListKind::Playlist { id, owned: true, public, description, .. } => {
                        if icon_button(ui, ic::EDIT, 15.0, th().muted, "Editar playlist").clicked() {
                            actions.push(Action::Dialog(Dialog::Playlist(PlaylistForm {
                                id: Some(id.clone()),
                                name: list.title.clone(),
                                description: description.clone(),
                                public: *public,
                                image: list.image.clone(),
                                ..Default::default()
                            })));
                        }
                        more_link(ui, &uri, actions);
                    }
                    ListKind::Playlist { .. } | ListKind::Album => {
                        save_button(app, ui, &uri, "Guardar", "En tu biblioteca", actions);
                        more_link(ui, &uri, actions);
                    }
                    ListKind::Show if !uri.is_empty() => {
                        save_button(app, ui, &uri, "Seguir", "Siguiendo", actions);
                        more_link(ui, &uri, actions);
                    }
                    _ => {}
                }
                if app.view == View::Top && !app.youtube() {
                    for (label, r) in [("Último mes", "short_term"), ("6 meses", "medium_term"), ("Un año", "long_term")] {
                        if chip(ui, label, app.top_range == r).clicked() {
                            actions.push(Action::TopRange(r));
                        }
                    }
                }
                // A la derecha si cabe; si no, en su propia línea.
                if !placed && ui.available_width() > 190.0 {
                    placed = true;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(10.0);
                        search(ui, 170.0);
                    });
                }
            });
        });
    });
    ui.add_space(8.0);
    if let Some(note) = &list.note {
        ui.label(muted(note));
    }
    if !placed {
        ui.horizontal(|ui| search(ui, 220.0));
    }
    app.filter = filter;
}

fn library_view(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    // Se filtra desde la barra lateral.
    ui.label(bold("Tu biblioteca", 28.0));
    ui.add_space(6.0);
    let area = ui.available_rect_before_wrap();
    if !app.library_loaded {
        reveal(ui, "library", area, false, th().bg);
        match app.library_error.clone() {
            None => skeleton::cards(ui, false, app.lib_filter == LibFilter::Artists),
            Some(e) => {
                if skeleton::error(ui, &e) {
                    actions.push(Action::Reload);
                }
            }
        }
        return;
    }
    let items = crate::nav::items(app);
    if items.is_empty() {
        ui.label(muted("No hay nada que coincida."));
    }
    let cols = (((ui.available_width() + CARD_GAP.x) / (CARD + CARD_GAP.x)) as usize).max(1);
    ui.spacing_mut().item_spacing = CARD_GAP;
    ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, CARD_H, items.len().div_ceil(cols), |ui, rows| {
        for row in rows {
            ui.horizontal(|ui| {
                for it in items.iter().skip(row * cols).take(cols) {
                    let c = Card {
                        title: &it.title,
                        subtitle: &it.subtitle,
                        image: it.image.clone(),
                        round: it.filter == LibFilter::Artists,
                        icon: crate::nav::lib_icon(it.filter),
                        play: (it.filter != LibFilter::Shows).then(|| Action::PlayContext(it.uri.clone(), false)),
                        open: nav(&it.uri),
                        uri: &it.uri,
                        twin: None,
                    };
                    card(ui, c, actions);
                }
            });
        }
    });
    reveal(ui, "library", area, true, th().bg);
}

/// Al lado de las canciones mide lo mismo que ellas; a todo el ancho, lo justo.
pub(crate) fn best_height(ui: &Ui) -> f32 {
    if ui.available_width() > 400.0 { 132.0 } else { 4.0 * ROW_H }
}

/// El resultado principal y las canciones: uno al lado del otro si caben, si no en columna.
pub(crate) fn best_layout(ui: &mut Ui, best: impl FnOnce(&mut Ui), songs: impl FnOnce(&mut Ui)) {
    let full = ui.available_width();
    if full < 760.0 {
        best(ui);
        songs(ui);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 28.0;
        let side = (full * 0.36).min(380.0);
        for (w, add) in [(side, Box::new(best) as Box<dyn FnOnce(&mut Ui)>), (full - side - 28.0, Box::new(songs))] {
            ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing.x = 8.0;
                add(ui);
            });
        }
    });
}

/// La tarjeta grande de lo que mejor encaja. Una canción suena; lo demás se abre.
fn best_card(app: &MicroMusicApp, ui: &mut Ui, b: &api::Best, actions: &mut Actions) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), best_height(ui)), Sense::click());
    let flat = rect.height() < 200.0;
    let hovered = ui.rect_contains_pointer(rect);
    ui.painter().rect_filled(rect, 10.0, if hovered { th().selected } else { th().field });
    let img = Rect::from_min_size(rect.min + Vec2::splat(if flat { 16.0 } else { 20.0 }), Vec2::splat(100.0));
    let round = b.uri.split(':').nth(1) == Some("artist");
    cover(ui, img, b.image.as_deref(), if round { 50.0 } else { 6.0 }, if round { ic::PERSON } else { ic::NOTE });
    let at = if flat { pos2(img.right() + 18.0, img.top() + 20.0) } else { pos2(img.left(), img.bottom() + 16.0) };
    let w = rect.right() - 20.0 - at.x;
    marks::paint(ui.painter(), pos2(rect.right() - 20.0, rect.top() + 30.0), &b.uri, None, 1.0);
    text_bold(ui, at, &b.title, 26.0, th().text, if flat { w - 64.0 } else { w });
    text(ui, at + vec2(0.0, 38.0), &b.detail, 13.5, th().muted, w - 64.0);
    let open = nav(&b.uri);
    let single = open.is_none();
    let play = || {
        let current = if single { b.uri == app.now.uri } else { b.uri == app.now.context_uri };
        match (current, single) {
            (true, _) => Action::Ctl(Ctl::TogglePlay),
            (_, true) => Action::PlayOne(Track { uri: b.uri.clone(), ..Default::default() }),
            _ => Action::PlayContext(b.uri.clone(), false),
        }
    };
    let on_button = hovered && !b.uri.starts_with("spotify:show:") && {
        let r = Rect::from_center_size(rect.right_bottom() - vec2(40.0, 40.0), Vec2::splat(44.0));
        let current = app.now.playing && (b.uri == app.now.uri || b.uri == app.now.context_uri);
        let (icon, tip) = if current { (ic::PAUSE, "Pausa") } else { (ic::PLAY, "Reproducir") };
        let hit = play_circle(ui, r, icon, tip).clicked();
        if hit {
            actions.push(play());
        }
        hit
    };
    if resp.clicked() && !on_button {
        actions.push(open.unwrap_or_else(play));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).context_menu(|ui| link_menu(ui, &b.uri, actions));
}

fn search_view(app: &mut MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    let edit = ui.add(
        egui::TextEdit::singleline(&mut app.search_query)
            .hint_text("Canciones, artistas, álbumes, podcasts…")
            .font(FontId::proportional(16.0))
            .desired_width(ui.available_width().min(560.0))
            .margin(vec2(14.0, 9.0)),
    );
    if std::mem::take(&mut app.focus_search) {
        edit.request_focus();
    }
    if edit.changed() {
        actions.push(Action::SearchTyped);
    }
    if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        actions.push(Action::SearchNow);
    }
    ui.add_space(4.0);

    if app.search_query.trim().is_empty() {
        let recent = &app.config.recent_searches;
        if !recent.is_empty() {
            section(ui, "Búsquedas recientes");
            ui.horizontal_wrapped(|ui| {
                for q in recent {
                    if chip(ui, q, false).clicked() {
                        actions.push(Action::SearchRecent(q.clone()));
                    }
                }
                if ui.link("Borrar").clicked() {
                    actions.push(Action::ClearRecent);
                }
            });
        }
        return;
    }
    ui.horizontal_wrapped(|ui| {
        for (label, t) in [
            ("Todo", SearchTab::All),
            ("Canciones", SearchTab::Tracks),
            ("Artistas", SearchTab::Artists),
            ("Álbumes", SearchTab::Albums),
            ("Playlists", SearchTab::Playlists),
            ("Podcasts", SearchTab::Shows),
            ("Episodios", SearchTab::Episodes),
        ] {
            if app.youtube() && matches!(t, SearchTab::Shows | SearchTab::Episodes) {
                continue;
            }
            if chip(ui, label, app.search_tab == t).clicked() {
                actions.push(Action::SearchTab(t));
            }
        }
    });
    let area = ui.available_rect_before_wrap();
    let Some(res) = &app.search else {
        reveal(ui, "search", area, false, th().bg);
        match &app.search_error {
            None => skeleton::search(ui, app.search_tab),
            Some(e) => {
                if skeleton::error(ui, e) {
                    actions.push(Action::Reload);
                }
            }
        }
        return;
    };
    let all = app.search_tab == SearchTab::All;
    let mut any = false;
    ScrollArea::vertical().id_salt(("search", app.search_tab as u8)).auto_shrink([false, false]).drag_to_scroll(false).show(ui, |ui| {
        let rows = |ui: &mut Ui, title: &str, tracks: Vec<&Track>, src: ListSrc, show_album: bool, actions: &mut Actions| {
            if tracks.is_empty() {
                return false;
            }
            if all {
                section(ui, title);
            } else {
                ui.add_space(8.0);
            }
            let o = RowOpts { src, show_cover: true, show_album, editable: false, reorder: false };
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let most = if !all { usize::MAX } else if res.best.is_some() { 4 } else { 5 };
                for (i, t) in tracks.into_iter().enumerate().take(most) {
                    track_row(app, ui, i, t, o, actions);
                }
            });
            true
        };
        let songs: Vec<&Track> = res.tracks.iter().flat_map(|p| &p.items).collect();
        if let (Some(b), true) = (&res.best, all) {
            any = true;
            let mut later = Vec::new();
            best_layout(
                ui,
                |ui| {
                    section(ui, "Resultado principal");
                    best_card(app, ui, b, actions);
                },
                |ui| {
                    rows(ui, "Canciones", songs, ListSrc::SearchTracks, true, &mut later);
                },
            );
            actions.extend(later);
        } else {
            any |= rows(ui, "Canciones", songs, ListSrc::SearchTracks, true, actions);
        }
        let mut cards = |ui: &mut Ui, title: &str, n: usize, add: &mut dyn FnMut(&mut Ui)| {
            if n == 0 {
                return;
            }
            any = true;
            if all {
                section(ui, title);
                shelf(ui, title, |ui| add(ui));
            } else {
                ui.add_space(8.0);
                card_grid(ui, |ui| add(ui));
            }
        };
        if let Some(p) = &res.artists {
            cards(ui, "Artistas", p.items.iter().flatten().count(), &mut |ui| p.items.iter().flatten().for_each(|a| artist_card(ui, a, actions)));
        }
        if let Some(p) = &res.albums {
            cards(ui, "Álbumes", p.items.iter().flatten().count(), &mut |ui| p.items.iter().flatten().for_each(|a| album_card(ui, a, false, actions)));
        }
        if let Some(p) = &res.playlists {
            cards(ui, "Playlists", p.items.iter().flatten().count(), &mut |ui| p.items.iter().flatten().for_each(|p| playlist_card(ui, p, actions)));
        }
        if let Some(p) = &res.shows {
            cards(ui, "Podcasts", p.items.iter().flatten().count(), &mut |ui| p.items.iter().flatten().for_each(|s| show_card(ui, s, actions)));
        }
        if let Some(p) = &res.episodes {
            any |= rows(ui, "Episodios", p.items.iter().flatten().collect(), ListSrc::SearchEpisodes, false, actions);
        }
        if !any && !app.loading {
            ui.add_space(20.0);
            ui.label(muted("Sin resultados. Prueba con otras palabras."));
        }
        if app.loading {
            match app.search_tab {
                SearchTab::Tracks | SearchTab::Episodes => skeleton::rows(ui, Some(3), true, app.search_tab == SearchTab::Tracks),
                t => skeleton::cards(ui, true, t == SearchTab::Artists),
            }
        } else if app.search_more {
            ui.add_space(10.0);
            if ui.button("Cargar más").clicked() {
                actions.push(Action::SearchMore);
            }
        }
        ui.add_space(20.0);
    });
    reveal(ui, "search", area, true, th().bg);
}

fn welcome_view(app: &MicroMusicApp, ui: &mut Ui, actions: &mut Actions) {
    ui.add_space(50.0);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(96.0), Sense::hover());
        logo(ui, r);
        ui.add_space(14.0);
        ui.label(bold("MicroMusic", 30.0));
        let youtube = app.youtube();
        let ready = youtube || !app.config.client_id.trim().is_empty();
        ui.label(muted(if youtube && app.session_expired {
            "Google cerró la sesión. Entra otra vez: tu configuración sigue guardada."
        } else if youtube {
            "Entra con tu cuenta de Google para ver tu biblioteca de YouTube Music."
        } else if app.session_expired {
            "Spotify cierra las sesiones a los 6 meses. Entra otra vez: tu configuración sigue guardada."
        } else if ready {
            "Entra con tu cuenta de Spotify para ver tu biblioteca."
        } else {
            "La primera vez hay que conectar MicroMusic con Spotify. Solo se hace una vez."
        }));
        ui.add_space(14.0);
        if app.login_pending {
            ui.spinner();
            ui.label(muted(if youtube { "Entra en la ventana de Google…" } else { "Acepta en el navegador…" }));
        } else if ready {
            if primary_button(ui, if youtube { "Entrar con Google" } else { "Entrar con Spotify" }).clicked() {
                actions.push(Action::Login);
            }
        } else if primary_button(ui, "Empezar").clicked() {
            actions.push(Action::OpenSetup);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveals_from_the_top_left() {
        assert!((0..=10).all(|i| reveal_alpha(0.0, i as f32 / 10.0) == 0.0));
        assert!((0..=10).all(|i| reveal_alpha(1.0, i as f32 / 10.0) == 1.0));
        assert!(reveal_alpha(0.4, 0.0) > reveal_alpha(0.4, 0.5));
        assert!(reveal_alpha(0.4, 0.3) > reveal_alpha(0.4, 0.9));
    }

    use egui::{Event, PointerButton, RawInput};

    fn frame(ctx: &egui::Context, u: &Update, events: Vec<Event>) -> Vec<Action> {
        let mut actions = Vec::new();
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 760.0)));
        let _ = ctx.run(RawInput { screen_rect, events, ..Default::default() }, |ctx| update_dialog(u, ctx, &mut actions));
        actions
    }

    /// Pulsa en toda la pantalla: cada botón hace lo suyo y solo fuera del cuadro se cierra.
    #[test]
    fn update_popup_clicks() {
        let ctx = egui::Context::default();
        load_fonts(&ctx);
        let idle = Update::Available(crate::release::example());
        let busy = Update::Downloading(crate::release::example(), Default::default());
        for fast in [false, true] {
            let (mut install, mut later) = (Vec::new(), Vec::new());
            for y in (4..760).step_by(12) {
                for x in (4..1180).step_by(16) {
                    let pos = pos2(x as f32, y as f32);
                    let press = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                    let steps = if fast {
                        vec![vec![Event::PointerMoved(pos), press(true), press(false)]]
                    } else {
                        vec![vec![Event::PointerMoved(pos)], vec![press(true)], vec![press(false)]]
                    };
                    let click = |u: &Update| {
                        let mut a = frame(&ctx, u, vec![Event::PointerGone]);
                        steps.iter().for_each(|s| a.extend(frame(&ctx, u, s.clone())));
                        a.extend(frame(&ctx, u, vec![]));
                        a
                    };
                    match click(&idle).as_slice() {
                        [] => {}
                        [Action::InstallUpdate] => install.push(pos),
                        [Action::ShowUpdate(false)] => later.push(pos),
                        a => panic!("{} acciones en {pos:?}", a.len()),
                    }
                    if x % 5 == 0 && y % 5 == 0 {
                        assert!(click(&busy).is_empty(), "no se puede cerrar mientras descarga");
                    }
                }
            }
            assert!(install.len() >= 10, "el botón de actualizar no responde (rápido: {fast})");
            let button = Rect::from_points(&install);
            assert!(!later.iter().any(|p| button.contains(*p)), "actualizar también cierra (rápido: {fast})");
            assert!(later.contains(&pos2(4.0, 4.0)));
        }
    }
}
