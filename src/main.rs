// En modo release no abrimos una consola negra junto a la ventana.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! MicroMusic — reproductor de Spotify ligero escrito en Rust.
//!
//! Módulos:
//! - `config`  : ajustes y tokens guardados en disco.
//! - `auth`    : login OAuth (PKCE) con el navegador.
//! - `api`     : cliente de la Spotify Web API.
//! - `setup`   : guía paso a paso de la primera vez.
//! - `soloist` : arranca y controla Spotify Soloist (el que reproduce el audio).
//! - `audio`   : vúmetro y ecualizador, sobre `wasapi` (el sonido de Windows).
//! - `updater` : mantiene Soloist al día (caduca cada 90 días).
//! - `release` : avisa de versiones nuevas de MicroMusic y las instala.
//! - `mdns`    : anuncia Soloist en la red para emparejarlo.
//! - `media`   : teclas multimedia y panel de Windows.
//! - `taskbar` : botones en la vista previa de la barra de tareas.
//! - `dj`      : mezcla por bloques con música conocida y parecida.
//! - `picture` : prepara la imagen de una playlist.
//! - `stats`   : cuánto escuchas, solo en este PC.
//! - `app`     : estado y lógica de la aplicación.
//! - `views`   : la interfaz gráfica (egui).
//! - `nav`     : la barra lateral.
//! - `profile` : tu perfil y tus estadísticas.
//! - `settings`: la pantalla de ajustes, con el ecualizador.
//! - `vinyl`   : el disco y el vúmetro de la vista grande.
//! - `youtube` : YouTube Music como alternativa a Spotify.

mod api;
mod app;
mod audio;
mod aurora;
mod auth;
mod config;
mod covers;
mod dj;
mod emoji;
mod frame;
mod fusion;
mod jam;
mod link;
mod marks;
mod mdns;
mod media;
mod nav;
mod news;
mod partner;
mod picture;
mod profile;
mod release;
#[cfg(feature = "pruebas")]
mod remote;
mod settings;
mod setup;
mod skeleton;
mod soloist;
mod stats;
mod taskbar;
mod themes;
mod updater;
mod views;
mod vinyl;
mod wasapi;
mod youtube;

/// Puerto local que solo puede tener abierto un MicroMusic a la vez.
const INSTANCE_PORT: u16 = 48_731;

fn instance_port() -> Option<u16> {
    #[cfg(feature = "pruebas")]
    if let Some(p) = std::env::var("MICROMUSIC_PUERTO").ok().and_then(|p| p.parse().ok()) {
        return Some(p);
    }
    config::custom_dir().is_none().then_some(INSTANCE_PORT)
}

fn main() -> eframe::Result<()> {
    let invited = link::from_args(std::env::args());
    // Lo que venga en un enlace no es una orden: solo se miran cuando se abre sin él.
    let has = |flag: &str| invited.is_none() && std::env::args().any(|a| a == flag);
    // El instalador usa esto para dejar listo el reproductor de Spotify, sin abrir ventana.
    if has("--instalar-reproductor") {
        std::process::exit(if updater::ensure_installed().is_ok() { 0 } else { 1 });
    }
    // La ventana de Google se abre en un proceso aparte.
    if has(youtube::login::FLAG) {
        std::process::exit(youtube::login::window());
    }
    #[cfg(feature = "pruebas")]
    if let Some(id) = std::env::args().skip_while(|a| a != "--probar-youtube").nth(1) {
        let r = youtube::probe::run(&id, 12.0, 0.25);
        if let Err(e) = &r {
            println!("FALLO: {e:#}");
        }
        std::process::exit(r.is_err() as i32);
    }
    #[cfg(feature = "pruebas")]
    if std::env::args().any(|a| a == "--revisar-youtube") {
        std::process::exit(youtube::probe::review().map_err(|e| println!("FALLO: {e:#}")).is_err() as i32);
    }
    #[cfg(feature = "pruebas")]
    if let Some(list) = std::env::args().skip_while(|a| a != "--volcar-youtube").nth(1) {
        std::process::exit(youtube::probe::dump(&list).map_err(|e| println!("FALLO: {e:#}")).is_err() as i32);
    }
    // Dos MicroMusic a la vez se pelearían por el mismo reproductor.
    let invited = invited.flatten();
    let port = instance_port();
    let instance = port.and_then(|p| std::net::TcpListener::bind(("127.0.0.1", p)).ok());
    if let (None, Some(p)) = (&instance, port) {
        // Ya hay uno abierto: le pedimos que se muestre (y le damos la invitación) y salimos.
        if let Ok(open) = std::net::TcpStream::connect(("127.0.0.1", p)) {
            link::hand_over(open, invited.as_deref());
            return Ok(());
        }
    }
    link::keep(invited);
    if config::custom_dir().is_none() && jam::available() {
        link::register();
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-128.png")).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("MicroMusic")
            .with_icon(icon)
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([820.0, 520.0]),
        // OpenGL (glow) usa bastante menos memoria que wgpu (medido: ~115 MB vs ~370 MB).
        renderer: eframe::Renderer::Glow,
        // Sin multisampling ni buffers extra: no los necesitamos.
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        vsync: true,
        ..Default::default()
    };
    eframe::run_native(
        "MicroMusic",
        options,
        Box::new(|cc| {
            if let Some(listener) = instance {
                let ctx = cc.egui_ctx.clone();
                std::thread::spawn(move || {
                    for other in listener.incoming() {
                        link::keep(other.ok().and_then(link::receive));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        ctx.request_repaint();
                    }
                });
            }
            Ok(Box::new(app::MicroMusicApp::new(cc)))
        }),
    )
}
