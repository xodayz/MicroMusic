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
mod mdns;
mod media;
mod nav;
mod news;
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

/// Puerto local que solo puede tener abierto un MicroMusic a la vez.
const INSTANCE_PORT: u16 = 48_731;

fn main() -> eframe::Result<()> {
    // El instalador usa esto para dejar listo el reproductor de Spotify, sin abrir ventana.
    if std::env::args().any(|a| a == "--instalar-reproductor") {
        std::process::exit(if updater::ensure_installed().is_ok() { 0 } else { 1 });
    }
    // Dos MicroMusic a la vez se pelearían por el mismo reproductor.
    let instance = match std::net::TcpListener::bind(("127.0.0.1", INSTANCE_PORT)) {
        _ if config::custom_dir().is_some() => None,
        Ok(l) => Some(l),
        // Ya hay uno abierto: le pedimos que se muestre y salimos.
        Err(_) if std::net::TcpStream::connect(("127.0.0.1", INSTANCE_PORT)).is_ok() => return Ok(()),
        Err(_) => None,
    };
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
                    for _ in listener.incoming() {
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
