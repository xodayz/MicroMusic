//! Carátulas: descarga con reintentos, caché en disco y miniaturas al tamaño justo.
//!
//! Los servidores de imágenes de Spotify a veces no aceptan muchas conexiones seguidas,
//! así que usamos pocas, las reutilizamos y reintentamos. Las imágenes que llevan un rato
//! sin dibujarse se sueltan de la memoria: volver a mostrarlas sale del disco, no de la red.

use egui::{ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

const WORKERS: usize = 4;
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Frames sin dibujarse antes de soltar una imagen de la memoria.
const UNUSED_FRAMES: u64 = 40;
const KEEP_ON_DISK: Duration = Duration::from_secs(30 * 24 * 3600);

/// (dirección, lado en píxeles)
type Id = (String, u32);

enum State {
    Loading,
    /// La textura y desde cuándo está, para que aparezca con un fundido.
    Ready(TextureHandle, Instant),
    Failed(Instant),
}

struct Entry {
    state: State,
    last_used: u64,
}

#[derive(Default)]
struct Shared {
    entries: Mutex<HashMap<Id, Entry>>,
    /// Pila: lo último pedido (lo que se ve ahora) se carga primero.
    jobs: Mutex<Vec<Id>>,
    wake: Condvar,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Tamaños fijos para no guardar la misma carátula en veinte medidas parecidas.
fn bucket(px: f32) -> u32 {
    [64, 128, 256, 512].into_iter().find(|b| px <= *b as f32 * 1.1).unwrap_or(1024)
}

const FADE: f32 = 0.22;

/// Devuelve la textura y su opacidad si ya está; si no, la pide y devuelve `None`.
pub fn get(ctx: &egui::Context, url: &str, size: f32) -> Option<(egui::TextureId, f32)> {
    let shared = SHARED.get_or_init(|| start(ctx));
    let id = (url.to_owned(), bucket(size * ctx.pixels_per_point()));
    let frame = ctx.cumulative_pass_nr();
    let mut entries = shared.entries.lock().unwrap();
    if let Some(e) = entries.get_mut(&id) {
        e.last_used = frame;
        match &e.state {
            State::Ready(t, since) => {
                let alpha = (since.elapsed().as_secs_f32() / FADE).min(1.0);
                if alpha < 1.0 {
                    ctx.request_repaint();
                }
                return Some((t.id(), alpha));
            }
            State::Loading => return None,
            State::Failed(at) if at.elapsed() < Duration::from_secs(20) => return None,
            State::Failed(_) => e.state = State::Loading,
        }
    } else {
        entries.insert(id.clone(), Entry { state: State::Loading, last_used: frame });
    }
    drop(entries);
    shared.jobs.lock().unwrap().push(id);
    shared.wake.notify_one();
    None
}

/// Suelta de la memoria lo que ya no se dibuja.
pub fn sweep(ctx: &egui::Context) {
    let Some(shared) = SHARED.get() else { return };
    let frame = ctx.cumulative_pass_nr();
    shared.entries.lock().unwrap().retain(|_, e| frame.saturating_sub(e.last_used) < UNUSED_FRAMES);
}

fn start(ctx: &egui::Context) -> Arc<Shared> {
    let shared = Arc::new(Shared::default());
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_millis(1200))
        .timeout(Duration::from_secs(15))
        .max_idle_connections_per_host(WORKERS)
        .build();
    let dir = cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    for _ in 0..WORKERS {
        let (shared, agent, ctx, dir) = (shared.clone(), agent.clone(), ctx.clone(), dir.clone());
        std::thread::spawn(move || worker(&shared, &agent, &ctx, &dir));
    }
    std::thread::spawn(move || clean_disk(&dir));
    shared
}

fn worker(shared: &Shared, agent: &ureq::Agent, ctx: &egui::Context, dir: &std::path::Path) {
    loop {
        let id = {
            let mut jobs = shared.jobs.lock().unwrap();
            loop {
                match jobs.pop() {
                    Some(id) => break id,
                    None => jobs = shared.wake.wait(jobs).unwrap(),
                }
            }
        };
        // Si mientras esperaba en la cola se dejó de ver, no se descarga.
        if !shared.entries.lock().unwrap().contains_key(&id) {
            continue;
        }
        let state = match load(agent, dir, &id.0, id.1) {
            Some(img) => State::Ready(ctx.load_texture("cover", img, TextureOptions::LINEAR), Instant::now()),
            None => State::Failed(Instant::now()),
        };
        if let Some(e) = shared.entries.lock().unwrap().get_mut(&id) {
            e.state = state;
        }
        ctx.request_repaint();
    }
}

fn load(agent: &ureq::Agent, dir: &std::path::Path, url: &str, side: u32) -> Option<ColorImage> {
    let file = dir.join(file_name(url));
    if let Some(img) = std::fs::read(&file).ok().and_then(|b| thumbnail(&b, side)) {
        return Some(img);
    }
    let bytes = (0..7).find_map(|n| {
        std::thread::sleep(Duration::from_millis(100 * n));
        download(agent, url)
    })?;
    let img = thumbnail(&bytes, side)?;
    let _ = std::fs::write(&file, &bytes);
    Some(img)
}

fn download(agent: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    agent.get(url).call().ok()?.into_reader().take(MAX_BYTES).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Decodifica, recorta al cuadrado y reduce (nunca amplía).
fn thumbnail(bytes: &[u8], side: u32) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let side = side.min(img.width().min(img.height())).max(1);
    let rgb = img.resize_to_fill(side, side, image::imageops::FilterType::Triangle).to_rgb8();
    Some(ColorImage::from_rgb([side as usize, side as usize], rgb.as_raw()))
}

fn cache_dir() -> PathBuf {
    crate::config::app_dir().join("covers")
}

fn file_name(url: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    format!("{:016x}.img", h.finish())
}

/// Borra de nuestra caché las carátulas de hace más de un mes.
fn clean_disk(dir: &std::path::Path) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let ours = f.path().extension().is_some_and(|e| e == "img");
        let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
        if ours && old.is_some_and(|age| age > KEEP_ON_DISK) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_are_square_and_never_upscaled() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(300, 200).write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert_eq!(thumbnail(png.get_ref(), 64).unwrap().size, [64, 64]);
        assert_eq!(thumbnail(png.get_ref(), 1024).unwrap().size, [200, 200]);
        assert!(thumbnail(b"no es una imagen", 64).is_none());
    }

    #[test]
    fn buckets_cover_every_size() {
        assert_eq!([bucket(40.0), bucket(70.0), bucket(150.0), bucket(900.0)], [64, 64, 256, 1024]);
    }
}
