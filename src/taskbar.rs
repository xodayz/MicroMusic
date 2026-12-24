//! Botones «anterior», «reproducir/pausar» y «siguiente» en la vista previa que Windows
//! enseña al pasar el ratón por el icono de la barra de tareas.

use crate::media::MediaKey;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::RefCell;
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Shell::{
    ITaskbarList3, TaskbarList, THBF_ENABLED, THBN_CLICKED, THB_FLAGS, THB_ICON, THB_TOOLTIP, THUMBBUTTON, THUMBBUTTONMASK,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateIcon, DefWindowProcW, DestroyIcon, GetSystemMetrics, RegisterWindowMessageW, SetWindowLongPtrW,
    GWLP_WNDPROC, HICON, SM_CXSMICON, WM_COMMAND, WNDPROC,
};

const PREV: u32 = 1;
const TOGGLE: u32 = 2;
const NEXT: u32 = 3;

struct State {
    list: ITaskbarList3,
    /// Lo que atendía los mensajes de la ventana antes que nosotros.
    before: WNDPROC,
    /// Mensaje con el que Windows avisa de que el botón de la barra ya existe. Se repite si
    /// el Explorador se reinicia, y entonces hay que volver a poner los nuestros.
    created: u32,
    tx: Sender<MediaKey>,
    ctx: egui::Context,
    playing: bool,
    icons: Vec<HICON>,
}

thread_local! {
    /// Solo se toca desde el hilo de la ventana. Las llamadas a Windows pueden volver a
    /// entrar en `on_message`, así que nunca se hacen con esto prestado.
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub struct Taskbar {
    hwnd: HWND,
    rx: Receiver<MediaKey>,
    playing: bool,
}

impl Taskbar {
    /// `None` si el sistema no lo permite; la app funciona igual sin ello.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let RawWindowHandle::Win32(h) = cc.window_handle().ok()?.as_raw() else { return None };
        let hwnd = HWND(h.hwnd.get());
        let (tx, rx) = channel();
        // SAFETY: estamos en el hilo que creó la ventana, y `on_message` pasa a quien
        // estaba antes todo lo que no es nuestro.
        unsafe {
            let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
            list.HrInit().ok()?;
            let created = RegisterWindowMessageW(w!("TaskbarButtonCreated"));
            STATE.with(|s| {
                *s.borrow_mut() =
                    Some(State { list, before: None, created, tx, ctx: cc.egui_ctx.clone(), playing: false, icons: Vec::new() })
            });
            let before = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, on_message as *const () as isize);
            STATE.with(|s| {
                if let Some(s) = s.borrow_mut().as_mut() {
                    s.before = std::mem::transmute::<isize, WNDPROC>(before);
                }
            });
        }
        show_buttons(hwnd, true);
        Some(Self { hwnd, rx, playing: false })
    }

    pub fn poll(&self) -> Vec<MediaKey> {
        self.rx.try_iter().collect()
    }

    /// Cambia entre «reproducir» y «pausar».
    pub fn update(&mut self, playing: bool) {
        if self.playing != playing {
            self.playing = playing;
            STATE.with(|s| {
                if let Some(s) = s.borrow_mut().as_mut() {
                    s.playing = playing;
                }
            });
            show_buttons(self.hwnd, false);
        }
    }
}

unsafe extern "system" fn on_message(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let (before, created) =
        STATE.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().map(|s| (s.before, s.created)))).unwrap_or((None, 0));
    if msg == WM_COMMAND && (w.0 >> 16) as u32 & 0xffff == THBN_CLICKED {
        let key = match w.0 as u32 & 0xffff {
            PREV => MediaKey::Prev,
            NEXT => MediaKey::Next,
            _ => MediaKey::Toggle,
        };
        let ctx = STATE.with(|s| {
            let s = s.try_borrow().ok()?;
            let s = s.as_ref()?;
            let _ = s.tx.send(key);
            Some(s.ctx.clone())
        });
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
        return LRESULT(0);
    }
    if created != 0 && msg == created {
        show_buttons(hwnd, true);
    }
    match before {
        Some(_) => CallWindowProcW(before, hwnd, msg, w, l),
        None => DefWindowProcW(hwnd, msg, w, l),
    }
}

/// Pone los botones (`add`) o actualiza los que ya hay.
fn show_buttons(hwnd: HWND, add: bool) {
    let Some((list, playing)) = STATE.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().map(|s| (s.list.clone(), s.playing))))
    else {
        return;
    };
    let light = light_taskbar();
    let middle = if playing { (Shape::Pause, "Pausa") } else { (Shape::Play, "Reproducir") };
    let wanted = [(PREV, Shape::Prev, "Anterior"), (TOGGLE, middle.0, middle.1), (NEXT, Shape::Next, "Siguiente")];
    let buttons: Vec<THUMBBUTTON> = wanted
        .into_iter()
        .filter_map(|(id, shape, tip)| {
            let mut b = THUMBBUTTON {
                dwMask: THUMBBUTTONMASK(THB_ICON.0 | THB_TOOLTIP.0 | THB_FLAGS.0),
                iId: id,
                hIcon: icon(shape, light)?,
                dwFlags: THBF_ENABLED,
                ..Default::default()
            };
            b.szTip.iter_mut().zip(tip.encode_utf16()).for_each(|(to, c)| *to = c);
            Some(b)
        })
        .collect();
    // SAFETY: `hwnd` es nuestra ventana y los iconos viven hasta la próxima actualización.
    let r = unsafe { if add { list.ThumbBarAddButtons(hwnd, &buttons) } else { list.ThumbBarUpdateButtons(hwnd, &buttons) } };
    #[cfg(feature = "pruebas")]
    {
        use std::io::Write;
        let log = std::fs::File::options().create(true).append(true).open(crate::config::app_dir().join("barra.log"));
        let _ = log.map(|mut f| writeln!(f, "poner={add} suena={playing} claro={light} botones={} {r:?}", buttons.len()));
    }
    let _ = r;
    let fresh = buttons.iter().map(|b| b.hIcon).collect();
    let old = STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(|s| std::mem::replace(&mut s.icons, fresh))));
    for i in old.into_iter().flatten() {
        unsafe { DestroyIcon(i) };
    }
}

/// ¿La barra de tareas está en modo claro? Si no se sabe, se da por oscura.
fn light_taskbar() -> bool {
    let (mut on, mut size) = (0u32, 4u32);
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut on as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    r.is_ok() && on != 0
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    Prev,
    Play,
    Pause,
    Next,
}

impl Shape {
    /// ¿Está dentro del dibujo el punto (x, y), de 0 a 1? Las barras van en dieciseisavos
    /// para que a tamaño normal (16 píxeles) salgan nítidas.
    fn contains(self, x: f32, y: f32) -> bool {
        let bar = |from: f32, to: f32| (from..to).contains(&x) && (0.1875..0.8125).contains(&y);
        // Triángulo con la base vertical en `base` y la punta en `tip`.
        let tri = |base: f32, tip: f32| {
            let k = (x - tip) / (base - tip);
            (0.0..=1.0).contains(&k) && (y - 0.5).abs() <= 0.32 * k
        };
        match self {
            Self::Play => tri(0.26, 0.84),
            Self::Pause => bar(0.25, 0.4375) || bar(0.5625, 0.75),
            Self::Next => tri(0.1875, 0.7) || bar(0.6875, 0.8125),
            Self::Prev => tri(0.8125, 0.3) || bar(0.1875, 0.3125),
        }
    }
}

/// Dibujo en BGRA de `n`×`n`, con los bordes suavizados.
fn pixels(shape: Shape, n: usize, light: bool) -> Vec<u8> {
    const SUB: usize = 8;
    let tone = if light { 0x20 } else { 0xff };
    let mut out = Vec::with_capacity(n * n * 4);
    for i in 0..n * n {
        let at = |cell: usize, sub: usize| (cell as f32 + (sub as f32 + 0.5) / SUB as f32) / n as f32;
        let hits = (0..SUB * SUB).filter(|s| shape.contains(at(i % n, s % SUB), at(i / n, s / SUB))).count();
        out.extend([tone, tone, tone, (hits * 255 / (SUB * SUB)) as u8]);
    }
    out
}

fn icon(shape: Shape, light: bool) -> Option<HICON> {
    let n = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    let color = pixels(shape, n as usize, light);
    // Máscara antigua de 1 bit, con filas múltiplo de 16 bits: manda la transparencia de `color`.
    let mask = vec![0u8; (n as usize).div_ceil(16) * 2 * n as usize];
    // SAFETY: los dos búferes tienen el tamaño que corresponde a `n`.
    unsafe { CreateIcon(None, n, n, 1, 32, mask.as_ptr(), color.as_ptr()) }.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_drawn_inside_the_box() {
        for shape in [Shape::Prev, Shape::Play, Shape::Pause, Shape::Next] {
            let p = pixels(shape, 16, false);
            let alpha = |x: usize, y: usize| p[(y * 16 + x) * 4 + 3];
            assert!((0..16).all(|i| alpha(i, 0) == 0 && alpha(i, 15) == 0 && alpha(0, i) == 0 && alpha(15, i) == 0), "{shape:?}");
            assert!(p.chunks(4).filter(|c| c[3] == 255).count() > 20, "{shape:?}");
        }
    }
}
