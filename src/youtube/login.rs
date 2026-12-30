//! Ventana de inicio de sesión de Google.
//!
//! Vive en un proceso propio (`micromusic --entrar-google`): así el navegador que lleva dentro
//! desaparece de la memoria en cuanto se cierra. Devuelve la sesión por su salida estándar,
//! que solo lee MicroMusic.

use super::session::Session;
use anyhow::{anyhow, bail, Result};
use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::Mutex;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Profile3, ICoreWebView2_13, COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE};
use windows_core::Interface;
use wry::{PageLoadEvent, WebContext, WebView, WebViewBuilder, WebViewExtWindows};

pub const FLAG: &str = "--entrar-google";
const FAILED: i32 = 3;
const REJECTED: i32 = 4;
const HOME: &str = "https://music.youtube.com/";
/// La que usa el botón «Acceder» de YouTube Music.
const START: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&hl=es&service=youtube&uilel=3&passive=true&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26app%3Ddesktop%26hl%3Des%26next%3Dhttps%253A%252F%252Fmusic.youtube.com%252F";
/// Veces que se vuelve a intentar si YouTube no recibe la sesión que Google acaba de abrir.
const TRIES: u32 = 3;

/// La ventana abierta, para poder cerrarla desde la app.
static OPEN: Mutex<Option<Child>> = Mutex::new(None);

/// Cierra la ventana si sigue abierta.
pub fn cancel() {
    if let Some(c) = OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = c.kill();
    }
}

/// Abre la ventana y espera a que el usuario entre. `None` si la cierra sin entrar.
pub fn ask() -> Result<Option<Session>> {
    const NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new(std::env::current_exe()?)
        .arg(FLAG)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .creation_flags(NO_WINDOW)
        .spawn()?;
    let mut pipe = child.stdout.take().ok_or_else(|| anyhow!("No se pudo abrir la ventana de Google"))?;
    *OPEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    // Termina cuando la ventana se cierra, también si se cierra desde aquí.
    let mut out = Vec::new();
    let read = pipe.read_to_end(&mut out);
    let child = OPEN.lock().unwrap_or_else(|e| e.into_inner()).take();
    let status = child.map(|mut c| c.wait()).transpose()?;
    // Cerrada desde la app no le dio tiempo a recoger.
    clean(&dir(), 30);
    read?;
    if status.is_some_and(|s| s.code() == Some(FAILED)) {
        bail!("No se pudo abrir la ventana de Google. Puede que a Windows le falte «WebView2 Runtime».");
    }
    if status.is_some_and(|s| s.code() == Some(REJECTED)) {
        bail!("YouTube no aceptó la entrada de Google. Mira que la hora de Windows sea correcta, apaga la VPN o el bloqueador si usas uno, y prueba otra vez.");
    }
    match out.is_empty() {
        true => Ok(None),
        false => Ok(Some(serde_json::from_slice(&out).map_err(|_| anyhow!("La sesión de Google llegó incompleta"))?)),
    }
}

enum Seen {
    /// Terminó de cargar YouTube Music: puede que ya haya sesión.
    Home,
    /// La página de error de YouTube: no le llegó la sesión.
    Oops,
    Agent(String),
}

/// El proceso de la ventana. Devuelve el código de salida.
pub fn window() -> i32 {
    let dir = dir();
    // Restos de una vez anterior que se cerrara de golpe.
    clean(&dir, 1);
    let result = run(&dir);
    clean(&dir, 80);
    match result {
        Ok(Some(s)) => serde_json::to_vec(&s).ok().and_then(|v| std::io::stdout().write_all(&v).ok()).map_or(FAILED, |_| 0),
        Ok(None) => 0,
        Err(e) if e.is::<Rejected>() => REJECTED,
        Err(_) => FAILED,
    }
}

fn dir() -> std::path::PathBuf {
    crate::config::app_dir().join("google")
}

/// Borra la carpeta del navegador, que tarda un momento en soltar sus archivos.
fn clean(dir: &std::path::Path, tries: u32) {
    for _ in 0..tries {
        let _ = std::fs::remove_dir_all(dir);
        if !dir.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[derive(Debug)]
struct Rejected;

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("YouTube no aceptó la entrada")
    }
}

impl std::error::Error for Rejected {}

/// Google le pasa la sesión a YouTube con cookies entre webs distintas, que el navegador puede
/// tomar por rastreo y bloquear. Un WebView2 antiguo no tiene este ajuste, y tampoco lo necesita.
fn allow_handover(web: &WebView) -> windows_core::Result<()> {
    unsafe {
        let profile = web.webview().cast::<ICoreWebView2_13>()?.Profile()?;
        profile.cast::<ICoreWebView2Profile3>()?.SetPreferredTrackingPreventionLevel(COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE)
    }
}

/// Qué hay que hacer al terminar de cargar una página.
fn seen(url: &str) -> Option<Seen> {
    let u = url::Url::parse(url).ok()?;
    match (u.host_str()?, u.path()) {
        ("music.youtube.com", _) => Some(Seen::Home),
        ("www.youtube.com", "/oops") => Some(Seen::Oops),
        _ => None,
    }
}

fn start() -> String {
    #[cfg(feature = "pruebas")]
    if let Ok(u) = std::env::var("MICROMUSIC_ENTRADA") {
        return u;
    }
    START.into()
}

fn run(dir: &std::path::Path) -> Result<Option<Session>> {
    let mut events = EventLoopBuilder::<Seen>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("Entrar en YouTube Music")
        .with_inner_size(tao::dpi::LogicalSize::new(520.0, 720.0))
        .build(&events)?;
    let mut context = WebContext::new(Some(dir.to_owned()));
    let (loaded, agent) = (events.create_proxy(), events.create_proxy());
    let web = WebViewBuilder::new_with_web_context(&mut context)
        // Modo privado: el navegador no escribe la sesión en disco.
        .with_incognito(true)
        .with_url("about:blank")
        .with_initialization_script("if (location.host === 'music.youtube.com') window.ipc.postMessage(navigator.userAgent)")
        .with_ipc_handler(move |m| {
            let _ = agent.send_event(Seen::Agent(m.body().clone()));
        })
        .with_on_page_load_handler(move |e, url| {
            if let Some(s) = seen(&url).filter(|_| matches!(e, PageLoadEvent::Finished)) {
                let _ = loaded.send_event(s);
            }
        })
        .build(&window)?;
    let _ = allow_handover(&web);
    web.load_url(&start())?;

    let found: Rc<RefCell<Option<Session>>> = Rc::default();
    let rejected: Rc<RefCell<bool>> = Rc::default();
    let (out, refused, mut agent, mut tries) = (found.clone(), rejected.clone(), String::new(), 0);
    events.run_return(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Seen::Agent(a)) => agent = a,
            Event::UserEvent(Seen::Home) => {
                let cookies = web.cookies_for_url(HOME).unwrap_or_default();
                let cookies = cookies.iter().map(|c| (c.name().to_owned(), c.value().to_owned())).collect();
                let s = Session::new(cookies, agent.clone());
                if s.signed_in() {
                    *out.borrow_mut() = Some(s);
                    *flow = ControlFlow::Exit;
                }
            }
            // Google ya sabe quién es: al pedirlo otra vez suele pasar sin preguntar nada. La última
            // vez se empieza de cero.
            Event::UserEvent(Seen::Oops) => {
                tries += 1;
                if tries > TRIES {
                    *refused.borrow_mut() = true;
                    *flow = ControlFlow::Exit;
                    return;
                }
                if tries == TRIES {
                    let _ = web.clear_all_browsing_data();
                }
                let _ = web.load_url(&start());
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            _ => {}
        }
    });
    if *rejected.borrow() {
        return Err(Rejected.into());
    }
    let s = found.borrow_mut().take();
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_youtube_did_not_get_the_session() {
        assert!(matches!(seen("https://music.youtube.com/?cbrd=1"), Some(Seen::Home)));
        assert!(matches!(seen("https://www.youtube.com/oops?reason=x"), Some(Seen::Oops)));
        for other in ["about:blank", "https://accounts.google.com/v3/signin", "https://www.youtube.com/signin?next=https://music.youtube.com/", "https://music.youtube.com.ejemplo.com/"] {
            assert!(seen(other).is_none(), "{other}");
        }
    }
}
