//! Ventana sin la barra de título de Windows: la app ocupa también esa franja y dibuja ella
//! los botones. El marco sigue siendo el de Windows, así que se conservan la sombra, las
//! esquinas redondas, los bordes para cambiar de tamaño y los acoplamientos (Win + flechas y
//! el menú que sale al dejar el ratón sobre «maximizar»).


use egui::{pos2, vec2, Align2, Color32, FontFamily, FontId, Pos2, Rect};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::RefCell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Separación entre los círculos, y del último al borde. La zona que responde es mayor
/// que el círculo y llega hasta la esquina.
const BUTTON: f32 = 30.0;
const CORNER: f32 = 10.0;
const HEIGHT: f32 = 40.0;
/// Lo que ocupan los tres botones.
const BUTTONS: f32 = 3.0 * BUTTON + CORNER;
const GOLD: Color32 = Color32::from_rgb(201, 171, 86);
const GREEN: Color32 = Color32::from_rgb(74, 180, 148);
const PINK: Color32 = Color32::from_rgb(218, 125, 155);
/// Franja de arriba desde la que se arrastra la ventana.
const BAND: f32 = 50.0;
/// Grosor del borde de arriba, que ahora queda dentro de la app.
const EDGE: f32 = 6.0;

struct State {
    /// Lo que atendía los mensajes de la ventana antes que nosotros.
    before: WNDPROC,
    ctx: egui::Context,
    scale: f32,
    layout: Layout,
    /// Botón bajo el ratón y botón pulsado, con los códigos `HT…` de Windows; 0 si ninguno.
    hover: u32,
    down: u32,
}

/// Qué hay en la franja de arriba, en puntos.
#[derive(Default)]
struct Layout {
    width: f32,
    band: f32,
    mini: bool,
    /// Lo que se puede pulsar: ahí la ventana no se arrastra.
    taken: Vec<Rect>,
}

impl Layout {
    /// Los botones, de derecha a izquierda. En el minirreproductor no se maximiza: el del
    /// medio es [`back_button`].
    fn buttons(&self) -> impl Iterator<Item = (u32, Rect)> + '_ {
        [HTCLOSE, HTMAXBUTTON, HTMINBUTTON]
            .into_iter()
            .enumerate()
            .filter(|(_, code)| !(self.mini && *code == HTMAXBUTTON))
            .map(|(i, code)| (code, slot(self.width, i)))
    }

    /// Qué parte de la ventana es el punto `p`, que está dentro de la app.
    fn hit(&self, p: Pos2, maximized: bool) -> u32 {
        if !maximized && p.y < EDGE {
            return match p.x {
                x if x < 2.0 * EDGE => HTTOPLEFT,
                x if x > self.width - 2.0 * EDGE => HTTOPRIGHT,
                _ => HTTOP,
            };
        }
        if let Some((code, _)) = self.buttons().find(|(_, r)| r.contains(p)) {
            return code;
        }
        if p.y < self.band && !self.taken.iter().any(|r| r.contains(p)) {
            return HTCAPTION;
        }
        HTCLIENT
    }
}

/// Zona del botón `i`, contando desde la derecha.
fn slot(width: f32, i: usize) -> Rect {
    let left = width - CORNER - (i + 1) as f32 * BUTTON;
    let right = if i == 0 { width } else { left + BUTTON };
    Rect::from_min_max(pos2(left, 0.0), pos2(right, HEIGHT))
}

/// Un círculo de color; al señalarlo enseña qué hace.
fn dot(p: &egui::Painter, slot: Rect, color: Color32, icon: char, on: bool, pressed: bool, focused: bool) {
    let center = pos2(slot.left() + BUTTON / 2.0, HEIGHT / 2.0 + 2.0);
    let color = if focused || on { color } else { color.gamma_multiply(0.55) };
    p.circle_filled(center, if pressed { 7.0 } else { 7.5 }, if pressed { color.gamma_multiply(0.8) } else { color });
    if on {
        p.text(center, Align2::CENTER_CENTER, icon, FontId::new(8.0, FontFamily::Name("icons".into())), Color32::from_black_alpha(210));
    }
}

/// En el minirreproductor, el círculo verde devuelve la ventana normal.
pub fn back_button(ui: &mut egui::Ui) -> egui::Response {
    let r = slot(ui.ctx().screen_rect().width(), 1);
    let resp = ui.interact(r, ui.id().with("back"), egui::Sense::click());
    let focused = ui.input(|i| i.focused);
    dot(ui.painter(), r, GREEN, '\u{E740}', resp.hovered(), resp.is_pointer_button_down_on(), focused);
    resp.on_hover_text("Volver a la ventana normal")
}

thread_local! {
    /// Solo se toca desde el hilo de la ventana. Las llamadas a Windows pueden volver a
    /// entrar en `on_message`, así que nunca se hacen con esto prestado.
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(f)))
}

/// Quita la barra de título. Si el sistema no lo permite, se queda la de siempre.
pub fn install(cc: &eframe::CreationContext<'_>) {
    let Some(RawWindowHandle::Win32(h)) = cc.window_handle().ok().map(|h| h.as_raw()) else { return };
    let hwnd = HWND(h.hwnd.get());
    let state = State { before: None, ctx: cc.egui_ctx.clone(), scale: 1.0, layout: Layout::default(), hover: 0, down: 0 };
    STATE.with(|s| *s.borrow_mut() = Some(state));
    // SAFETY: estamos en el hilo que creó la ventana, y `on_message` pasa a quien estaba
    // antes todo lo que no es nuestro.
    unsafe {
        let before = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, on_message as *const () as isize);
        if before == 0 {
            STATE.with(|s| *s.borrow_mut() = None);
            return;
        }
        with(|s| s.before = std::mem::transmute::<isize, WNDPROC>(before));
        // Para que Windows vuelva a preguntar cuánto mide el marco.
        SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

fn active(ctx: &egui::Context) -> bool {
    STATE.with(|s| s.try_borrow().is_ok_and(|s| s.is_some())) && !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

/// Hueco que hay que dejar a la derecha para no quedar debajo de los botones.
pub fn reserved(ctx: &egui::Context) -> f32 {
    if active(ctx) { BUTTONS } else { 0.0 }
}

/// Al pedir un tamaño, la app cuenta con una barra de título que ya no está: se descuenta.
pub fn without_title(ctx: &egui::Context, size: egui::Vec2) -> egui::Vec2 {
    if !active(ctx) {
        return size;
    }
    let extra = [SM_CYCAPTION, SM_CYSIZEFRAME, SM_CXPADDEDBORDER].iter().map(|m| unsafe { GetSystemMetricsForDpi(*m, 96) }).sum::<i32>();
    size - vec2(0.0, extra as f32)
}

/// Dibuja los botones y apunta qué zonas de arriba se pueden pulsar. Va al final de cada
/// fotograma, cuando ya está todo colocado.
pub fn show(ctx: &egui::Context, mini: bool) {
    if !active(ctx) {
        with(|s| s.layout = Layout::default());
        return;
    }
    let screen = ctx.screen_rect();
    let band = if mini { screen.height() } else { BAND };
    let taken = ctx.viewport(|v| {
        let all = v.this_pass.widgets.layers().flat_map(|(_, w)| w.iter());
        // El fondo de los diálogos ocupa toda la ventana, y con uno abierto también se mueve.
        let whole = |r: Rect| r.width() >= screen.width() * 0.95 && r.height() >= screen.height() * 0.95;
        all.filter(|w| w.sense.interactive() && w.interact_rect.top() < band && !whole(w.rect)).map(|w| w.interact_rect).collect()
    });
    let layout = Layout { width: screen.width(), band, mini, taken };
    let focused = ctx.input(|i| i.focused);
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("window-buttons")));
    let Some((hover, down)) = with(|s| (s.hover, s.down)) else { return };
    for (code, r) in layout.buttons() {
        let (color, icon) = match code {
            HTCLOSE => (PINK, '\u{E8BB}'),
            HTMINBUTTON => (GOLD, '\u{E921}'),
            _ if maximized => (GREEN, '\u{E923}'),
            _ => (GREEN, '\u{E922}'),
        };
        dot(&p, r, color, icon, hover == code, down == code, focused);
    }
    let scale = ctx.pixels_per_point();
    with(|s| {
        s.layout = layout;
        s.scale = scale;
    });
}

fn is_button(code: u32) -> bool {
    matches!(code, HTCLOSE | HTMAXBUTTON | HTMINBUTTON)
}

/// Cambia el botón señalado o pulsado y repinta solo si hace falta.
fn mark(hover: u32, down: u32) {
    let ctx = with(|s| {
        let changed = (s.hover, s.down) != (hover, down);
        (s.hover, s.down) = (hover, down);
        changed.then(|| s.ctx.clone())
    });
    if let Some(ctx) = ctx.flatten() {
        ctx.request_repaint();
    }
}

unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let before = STATE.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().and_then(|s| s.before)));
    let pass = || match before {
        Some(_) => CallWindowProcW(before, hwnd, msg, w, l),
        None => DefWindowProcW(hwnd, msg, w, l),
    };
    // A pantalla completa la ventana no tiene marco y no hay nada que hacer.
    if GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0 != WS_CAPTION.0 {
        return pass();
    }
    let code = w.0 as u32;
    let (hover, down) = with(|s| (s.hover, s.down)).unwrap_or_default();
    match msg {
        WM_NCCALCSIZE if w.0 != 0 => {
            let top = (*(l.0 as *const NCCALCSIZE_PARAMS)).rgrc[0].top;
            let r = pass();
            // Maximizada, la ventana se sale de la pantalla lo que mide el borde.
            let border = if IsZoomed(hwnd).as_bool() {
                let dpi = GetDpiForWindow(hwnd);
                GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
            } else {
                0
            };
            (*(l.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0].top = top + border;
            r
        }
        WM_NCHITTEST => {
            let r = pass();
            if r.0 as u32 != HTCLIENT {
                return r;
            }
            let mut p = POINT { x: l.0 as i16 as i32, y: (l.0 >> 16) as i16 as i32 };
            ScreenToClient(hwnd, &mut p);
            let zoomed = IsZoomed(hwnd).as_bool();
            let hit = with(|s| s.layout.hit(pos2(p.x as f32, p.y as f32) / s.scale, zoomed));
            hit.map_or(r, |h| LRESULT(h as isize))
        }
        WM_NCMOUSEMOVE => {
            mark(if is_button(code) { code } else { 0 }, if down == code { down } else { 0 });
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE | TME_NONCLIENT,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut t);
            pass()
        }
        WM_NCMOUSELEAVE => {
            mark(0, 0);
            pass()
        }
        // Si Windows atendiera estas pulsaciones, dibujaría encima sus botones antiguos.
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if is_button(code) => {
            mark(code, code);
            LRESULT(0)
        }
        // El minirreproductor no se maximiza con doble clic.
        WM_NCLBUTTONDBLCLK if code == HTCAPTION && with(|s| s.layout.mini) == Some(true) => LRESULT(0),
        WM_NCLBUTTONUP if is_button(code) => {
            mark(hover, 0);
            if down == code {
                let order = match code {
                    HTCLOSE => SC_CLOSE,
                    HTMINBUTTON => SC_MINIMIZE,
                    _ if IsZoomed(hwnd).as_bool() => SC_RESTORE,
                    _ => SC_MAXIMIZE,
                };
                PostMessageW(hwnd, WM_SYSCOMMAND, WPARAM(order as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        // Al pasar a otra pantalla se sumaría cada vez la barra que ya no está: vale la
        // medida que propone Windows.
        WM_DPICHANGED => {
            let to = *(l.0 as *const RECT);
            let r = pass();
            if !IsZoomed(hwnd).as_bool() {
                SetWindowPos(hwnd, None, to.left, to.top, to.right - to.left, to.bottom - to.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            r
        }
        _ => pass(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spot_does_its_own_thing() {
        let mut l = Layout { width: 1000.0, band: BAND, mini: false, taken: vec![Rect::from_min_size(pos2(300.0, 10.0), vec2(34.0, 34.0))] };
        let at = |l: &Layout, x: f32, y: f32| l.hit(pos2(x, y), false);
        assert_eq!([980.0, 940.0, 910.0].map(|x| at(&l, x, 20.0)), [HTCLOSE, HTMAXBUTTON, HTMINBUTTON]);
        assert_eq!([3.0, 500.0, 997.0].map(|x| at(&l, x, 2.0)), [HTTOPLEFT, HTTOP, HTTOPRIGHT]);
        // El hueco arrastra; un botón de la app y el contenido, no.
        assert_eq!([(500.0, 20.0), (310.0, 20.0), (500.0, 80.0)].map(|(x, y)| at(&l, x, y)), [HTCAPTION, HTCLIENT, HTCLIENT]);
        // Maximizada no hay borde: la esquina de la pantalla cierra.
        assert_eq!(l.hit(pos2(999.0, 0.0), true), HTCLOSE);
        l.mini = true;
        assert_eq!([980.0, 910.0].map(|x| at(&l, x, 20.0)), [HTCLOSE, HTMINBUTTON]);
    }
}
