//! Cliente mínimo de la Spotify Web API (https://api.spotify.com/v1). Si la cuenta es de
//! YouTube Music, las mismas preguntas van a `youtube::catalog`.
//!
//! Todas las funciones son bloqueantes: la interfaz las llama desde hilos
//! secundarios (ver `Backend` en app.rs) para no congelar la ventana.
//!
//! Los modelos usan `#[serde(default)]` en casi todo porque, desde 2026, Spotify
//! ha quitado o renombrado campos y no queremos que eso rompa la app.

use crate::auth;
use crate::config::{now_secs, Service, Tokens};
use crate::fusion::{self, once_each, owner, pair, weave};
use crate::youtube::catalog::Catalog;
use anyhow::{anyhow, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BASE: &str = "https://api.spotify.com/v1";
/// Espera máxima de una petición suelta y de cada intento de una carga con paciencia.
const TIMEOUT: Duration = Duration::from_secs(20);
const TRY_TIMEOUT: Duration = Duration::from_secs(12);
/// Cuánto se insiste con una petición antes de darla por perdida.
const PATIENCE: Duration = Duration::from_secs(30);

// ───────────────────────────── Modelos ─────────────────────────────

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Image {
    pub url: String,
    pub width: Option<u32>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ArtistRef {
    pub name: String,
    pub uri: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub uri: String,
    pub images: Option<Vec<Image>>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct AlbumRef {
    pub id: Option<String>,
    pub name: String,
    pub uri: String,
    pub images: Option<Vec<Image>>,
    pub artists: Vec<ArtistRef>,
    pub release_date: Option<String>,
    pub album_type: Option<String>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Track {
    pub id: Option<String>,
    pub name: String,
    pub uri: String,
    pub duration_ms: u64,
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub explicit: bool,
    pub is_local: bool,
    // Solo en episodios de podcast:
    pub images: Option<Vec<Image>>,
    pub show: Option<Show>,
    pub description: Option<String>,
    pub release_date: Option<String>,
    pub resume_point: Option<ResumePoint>,
    /// La misma canción en el otro servicio (ver `fusion.rs`).
    #[serde(skip)]
    pub twin: Option<String>,
}

impl Track {
    /// Se puede poner en una mezcla o en una cola.
    pub fn is_song(&self) -> bool {
        !self.is_local && is_song(&self.uri)
    }
    pub fn is_episode(&self) -> bool {
        self.uri.starts_with("spotify:episode:")
    }
    pub fn cover(&self, min: u32) -> Option<String> {
        pick_image(&self.images, min).or_else(|| self.album.as_ref().and_then(|a| pick_image(&a.images, min)))
    }
    /// En un episodio, el podcast hace de "artista".
    fn with_show(mut self, show: Option<&Show>) -> Self {
        if let Some(s) = show.cloned().or(self.show.take()) {
            self.artists = vec![ArtistRef { name: s.name, uri: s.uri }];
            if self.images.as_ref().is_none_or(|i| i.is_empty()) {
                self.images = s.images;
            }
        }
        self
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ResumePoint {
    pub fully_played: bool,
    pub resume_position_ms: u64,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Show {
    pub id: String,
    pub name: String,
    pub uri: String,
    pub images: Option<Vec<Image>>,
    pub publisher: Option<String>,
    pub description: Option<String>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Paging<T> {
    #[serde(default = "Vec::new")]
    pub items: Vec<T>,
    #[serde(default)]
    pub total: Option<u32>,
    #[serde(default)]
    pub next: Option<String>,
}

impl<T> Default for Paging<T> {
    fn default() -> Self {
        Self { items: Vec::new(), total: None, next: None }
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Owner {
    pub id: String,
    pub display_name: Option<String>,
}

/// Total de canciones de una playlist (el campo se llama `items` desde 2026, antes `tracks`).
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct CountRef {
    pub total: Option<u32>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub uri: String,
    pub description: Option<String>,
    pub images: Option<Vec<Image>>,
    pub owner: Owner,
    pub collaborative: bool,
    pub public: Option<bool>,
    pub items: Option<CountRef>,
    pub tracks: Option<CountRef>,
}

impl Playlist {
    pub fn total(&self) -> Option<u32> {
        self.items
            .as_ref()
            .and_then(|c| c.total)
            .or_else(|| self.tracks.as_ref().and_then(|c| c.total))
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct User {
    pub id: String,
    pub display_name: Option<String>,
    pub images: Option<Vec<Image>>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Device {
    pub id: Option<String>,
    pub name: String,
    pub is_active: bool,
    pub volume_percent: Option<u8>,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct PlaybackState {
    pub device: Option<Device>,
    pub shuffle_state: bool,
    pub repeat_state: String,
    pub progress_ms: Option<u64>,
    pub is_playing: bool,
    pub item: Option<Track>,
    pub context: Option<ContextRef>,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ContextRef {
    pub uri: String,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct SearchResults {
    pub tracks: Option<Paging<Track>>,
    pub albums: Option<Paging<Option<AlbumRef>>>,
    pub artists: Option<Paging<Option<Artist>>>,
    pub playlists: Option<Paging<Option<Playlist>>>,
    pub shows: Option<Paging<Option<Show>>>,
    pub episodes: Option<Paging<Option<Track>>>,
    /// Lo que mejor encaja, sea del tipo que sea.
    #[serde(deserialize_with = "best_match", rename = "best_match")]
    pub best: Option<Best>,
}

/// Una canción buscada en el otro servicio.
pub enum Match {
    Same(String),
    /// Ninguna es seguro la misma.
    Maybe(Vec<Track>),
}

/// Resultado principal de una búsqueda.
#[derive(Clone, Debug, PartialEq)]
pub struct Best {
    pub title: String,
    /// «Artista», «Canción · Nombre»…
    pub detail: String,
    pub image: Option<String>,
    pub uri: String,
}

/// Si viene de una forma inesperada, la búsqueda sigue sin él.
fn best_match<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Best>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(best_of(&v["items"][0]))
}

fn best_of(v: &serde_json::Value) -> Option<Best> {
    let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_owned();
    let (uri, title) = (text(&v["uri"]), text(&v["name"]));
    let by = |v: &serde_json::Value| {
        let names: Vec<&str> = v["artists"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
        names.join(", ")
    };
    let (kind, who, images) = match uri.split(':').nth(1)? {
        "track" => ("Canción", by(v), &v["album"]["images"]),
        "album" => (if v["album_type"] == "single" { "Sencillo" } else { "Álbum" }, by(v), &v["images"]),
        "artist" => ("Artista", String::new(), &v["images"]),
        "playlist" => ("Playlist", text(&v["owner"]["display_name"]), &v["images"]),
        "show" => ("Podcast", text(&v["publisher"]), &v["images"]),
        "episode" => ("Episodio", String::new(), &v["images"]),
        _ => return None,
    };
    let images: Option<Vec<Image>> = serde_json::from_value(images.clone()).ok();
    let detail = if who.is_empty() { kind.to_owned() } else { format!("{kind} · {who}") };
    let image = pick_image(&images, 200);
    (!title.is_empty()).then_some(Best { title, detail, image, uri })
}

/// ¿Es una canción? Las direcciones son «servicio:tipo:id».
pub fn is_song(uri: &str) -> bool {
    uri.split(':').nth(1) == Some("track")
}

/// Elige la imagen más pequeña que tenga al menos `min` píxeles de ancho.
pub fn pick_image(images: &Option<Vec<Image>>, min: u32) -> Option<String> {
    let images = images.as_ref()?;
    let mut sorted: Vec<&Image> = images.iter().collect();
    sorted.sort_by_key(|i| i.width.unwrap_or(0));
    sorted
        .iter()
        .find(|i| i.width.unwrap_or(u32::MAX) >= min)
        .or(sorted.last())
        .map(|i| i.url.clone())
}

pub fn artist_names(artists: &[ArtistRef]) -> String {
    artists
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

// ───────────────────────────── Cliente ─────────────────────────────

/// Fallo pasajero (red cortada, Spotify caído o saturado): merece la pena repetir.
#[derive(Debug)]
struct Transient {
    msg: String,
    /// Segundos que pide esperar Spotify.
    wait: Option<u64>,
}

impl std::fmt::Display for Transient {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}
impl std::error::Error for Transient {}

fn transient(msg: String) -> anyhow::Error {
    Transient { msg, wait: None }.into()
}

type KeepGoing = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Clone)]
pub struct Api {
    agent: ureq::Agent,
    client_id: String,
    tokens: Arc<Mutex<Tokens>>,
    base: String,
    /// Si está, las lecturas se repiten ante fallos pasajeros mientras devuelva `true`.
    keep: Option<KeepGoing>,
    /// La cuenta es de YouTube Music, o (con `fused`) también hay una de YouTube Music.
    youtube: Option<Arc<Catalog>>,
    fused: Option<Fused>,
}

/// Los dos servicios a la vez. Lo que tiene dueño va a su servicio; lo general, a los dos.
#[derive(Clone)]
struct Fused {
    prefer: Service,
    /// Fallos de uno solo: se enseña lo del otro y la app los recoge aquí.
    troubles: Arc<Mutex<Vec<(Service, String)>>>,
}

enum Method {
    Get,
    Put,
    Post,
    Delete,
}

impl Api {
    pub fn new(client_id: String, tokens: Tokens) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(TIMEOUT)
            .user_agent("MicroMusic/0.2")
            .build();
        #[allow(unused_mut)]
        let mut base = BASE.to_owned();
        #[cfg(feature = "pruebas")]
        if let Ok(b) = std::env::var("MICROMUSIC_API") {
            base = b;
        }
        Self { agent, client_id, tokens: Arc::new(Mutex::new(tokens)), base, keep: None, youtube: None, fused: None }
    }

    pub fn youtube(catalog: Arc<Catalog>) -> Self {
        Self { youtube: Some(catalog), ..Self::new(String::new(), Tokens::default()) }
    }

    /// Las dos cuentas en una.
    pub fn both(spotify: &Self, catalog: Arc<Catalog>, prefer: Service) -> Self {
        Self { youtube: Some(catalog), fused: Some(Fused { prefer, troubles: Arc::default() }), ..spotify.clone() }
    }

    /// La misma, con otro servicio preferido.
    pub fn preferring(&self, prefer: Service) -> Self {
        let fused = self.fused.as_ref().map(|f| Fused { prefer, ..f.clone() });
        Self { fused, ..self.clone() }
    }

    pub fn catalog(&self) -> Option<&Arc<Catalog>> {
        self.youtube.as_ref()
    }

    pub fn is_fused(&self) -> bool {
        self.fused.is_some()
    }

    /// ¿Solo hay YouTube Music?
    pub fn only_youtube(&self) -> bool {
        self.youtube.is_some() && self.fused.is_none()
    }

    pub fn half(&self, of: Service) -> Self {
        let mut one = Self { fused: None, ..self.clone() };
        if self.fused.is_some() && of == Service::Spotify {
            one.youtube = None;
        }
        one
    }

    pub fn troubles(&self) -> Vec<(Service, String)> {
        self.fused.as_ref().and_then(|f| f.troubles.lock().ok().map(|mut t| std::mem::take(&mut *t))).unwrap_or_default()
    }

    /// El catálogo de YouTube Music, si `what` (dirección o identificador) es suyo.
    fn tube(&self, what: &str) -> Option<&Arc<Catalog>> {
        self.youtube.as_ref().filter(|_| self.fused.is_none() || owner(what) == Service::Youtube)
    }

    /// Hace la misma pregunta a los dos a la vez. `join` recibe primero lo del preferido. Si uno
    /// falla, vale lo del otro.
    fn ask_both<T: Send>(&self, fused: &Fused, ask: impl Fn(&Self) -> Result<T> + Sync, join: impl FnOnce(T, T) -> T) -> Result<T> {
        let other = if fused.prefer == Service::Spotify { Service::Youtube } else { Service::Spotify };
        let (a, b) = (self.half(fused.prefer), self.half(other));
        let (a, b) = std::thread::scope(|s| {
            let b = s.spawn(|| ask(&b));
            (ask(&a), b.join().unwrap_or_else(|_| Err(anyhow!("hilo interrumpido"))))
        });
        let note = |of: Service, e: anyhow::Error| {
            if let Ok(mut t) = fused.troubles.lock() {
                t.push((of, e.to_string()));
            }
        };
        match (a, b) {
            (Ok(a), Ok(b)) => Ok(join(a, b)),
            (Ok(a), Err(e)) => {
                note(other, e);
                Ok(a)
            }
            (Err(e), Ok(b)) => {
                note(fused.prefer, e);
                Ok(b)
            }
            (Err(e), Err(_)) => Err(e),
        }
    }

    /// Copia que insiste ante fallos pasajeros, mientras `keep` diga que el resultado aún interesa.
    pub fn patient(&self, keep: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self { keep: Some(Arc::new(keep)), ..self.clone() }
    }

    pub fn renewal_reason(&self) -> Option<String> {
        if self.only_youtube() {
            return None;
        }
        self.tokens.lock().ok().and_then(|t| auth::renewal_reason(&t))
    }

    /// Devuelve un access token válido, renovándolo si ha caducado.
    fn token(&self, force_refresh: bool) -> Result<String> {
        let mut t = self.tokens.lock().map_err(|_| anyhow!("lock"))?;
        if force_refresh || now_secs() >= t.expires_at {
            *t = auth::refresh(&self.agent, &self.client_id, &t).map_err(|e| {
                let s = e.to_string();
                let passing = ["Error de red", "HTTP 5", "HTTP 429"].iter().any(|p| s.starts_with(p));
                if passing { transient(s) } else { e }
            })?;
        }
        Ok(t.access_token.clone())
    }

    fn request(
        &self,
        method: &Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<Option<ureq::Response>> {
        if self.only_youtube() {
            return Err(anyhow!("Esto no está disponible con YouTube Music"));
        }
        debug_assert!(!path.contains("youtube:"), "esto es de YouTube Music: {path}");
        let url = if path.starts_with("http") { path.to_owned() } else { format!("{}{path}", self.base) };
        let mut retried = false;
        let mut waited = false;
        loop {
            let token = self.token(retried)?;
            let verb = match method {
                Method::Get => "GET",
                Method::Put => "PUT",
                Method::Post => "POST",
                Method::Delete => "DELETE",
            };
            let mut req = self
                .agent
                .request(verb, &url)
                .timeout(timeout)
                .set("Authorization", &format!("Bearer {token}"));
            for (k, v) in query {
                req = req.query(k, v);
            }
            let result = match body {
                // Un texto suelto es una imagen en base64 (portada de playlist).
                Some(Value::String(s)) => req.set("Content-Type", "image/jpeg").send_string(s),
                Some(b) => req.send_json(b.clone()),
                None if matches!(method, Method::Get) => req.call(),
                // PUT/POST sin cuerpo: send_bytes envía "Content-Length: 0", que Spotify exige.
                None => req.send_bytes(&[]),
            };
            match result {
                Ok(resp) if resp.status() == 204 => return Ok(None),
                Ok(resp) => return Ok(Some(resp)),
                Err(ureq::Error::Status(401, _)) if !retried => {
                    retried = true;
                    continue;
                }
                Err(ureq::Error::Status(429, resp)) => {
                    let wait = resp.header("Retry-After").unwrap_or("?").to_owned();
                    // Límite breve: esperamos una vez y repetimos sin molestar.
                    if let (false, Ok(s @ 0..=5)) = (waited, wait.parse::<u64>()) {
                        waited = true;
                        std::thread::sleep(Duration::from_secs(s + 1));
                        continue;
                    }
                    let msg = format!("Spotify limitó las peticiones; reintenta en {wait} s");
                    return Err(Transient { msg, wait: wait.parse().ok() }.into());
                }
                Err(ureq::Error::Status(code, resp)) => {
                    let body = resp.into_string().unwrap_or_default();
                    let msg = serde_json::from_str::<Value>(&body)
                        .ok()
                        .and_then(|v| v["error"]["message"].as_str().map(str::to_owned))
                        .unwrap_or(body);
                    let msg = format!("HTTP {code}: {msg}");
                    return Err(if code >= 500 || code == 408 { transient(msg) } else { anyhow!(msg) });
                }
                Err(e) => return Err(transient(format!("Error de red: {e}"))),
            }
        }
    }

    fn try_get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)], timeout: Duration) -> Result<T> {
        let resp = self
            .request(&Method::Get, path, query, None, timeout)?
            .ok_or_else(|| anyhow!("Respuesta vacía"))?;
        // Primero entera y luego se interpreta: así se distingue un corte de un formato inesperado.
        let body = resp.into_string().map_err(|e| transient(format!("Error de red: {e}")))?;
        Ok(serde_json::from_str(&body)?)
    }

    fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let Some(keep) = &self.keep else { return self.try_get(path, query, TIMEOUT) };
        let start = Instant::now();
        let mut pause = Duration::from_millis(500);
        loop {
            let left = PATIENCE.saturating_sub(start.elapsed()).max(Duration::from_secs(3));
            let e = match self.try_get(path, query, left.min(TRY_TIMEOUT)) {
                Ok(v) => return Ok(v),
                Err(e) => e,
            };
            let Some(t) = e.downcast_ref::<Transient>() else { return Err(e) };
            let wait = t.wait.map_or(pause, |s| Duration::from_secs(s.saturating_add(1)));
            if start.elapsed().saturating_add(wait) > PATIENCE {
                return Err(e);
            }
            let until = Instant::now() + wait;
            while Instant::now() < until {
                if !keep() {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            pause = (pause * 2).min(Duration::from_secs(5));
        }
    }

    fn send(&self, method: Method, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<()> {
        self.request(&method, path, query, body.as_ref(), TIMEOUT)?;
        Ok(())
    }

    /// Recorre un endpoint paginado entregando cada página a `f`; para si `f` devuelve `false`.
    fn pages<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        f: &mut dyn FnMut(Vec<T>, Option<u32>) -> bool,
    ) -> Result<()> {
        let mut page: Paging<T> = self.get(path, query)?;
        loop {
            let next = page.next.take();
            if !f(std::mem::take(&mut page.items), page.total) {
                return Ok(());
            }
            match next {
                Some(url) => page = self.get(&url, &[])?,
                None => return Ok(()),
            }
        }
    }

    /// Todas las páginas juntas (hasta `max` elementos).
    fn get_all<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)], max: usize) -> Result<Vec<T>> {
        let mut out = Vec::new();
        self.pages(path, query, &mut |mut items, _| {
            out.append(&mut items);
            out.len() < max
        })?;
        Ok(out)
    }

    // ── Usuario y biblioteca ──

    pub fn me(&self) -> Result<User> {
        if let Some(y) = self.youtube.as_ref().filter(|_| self.fused.is_none()) {
            return y.me();
        }
        self.get("/me", &[])
    }

    pub fn my_playlists(&self) -> Result<Vec<Playlist>> {
        if let Some(f) = &self.fused {
            return self.ask_both(f, |a| a.my_playlists(), |a, b| weave(a, b));
        }
        if let Some(y) = &self.youtube {
            return y.my_playlists();
        }
        self.get_all("/me/playlists", &[("limit", "50")], 1000)
    }

    pub fn liked_tracks(&self, f: &mut dyn FnMut(Vec<Track>, Option<u32>) -> bool) -> Result<()> {
        if let Some(y) = self.youtube.as_ref().filter(|_| self.fused.is_none()) {
            return y.liked_tracks(f);
        }
        #[derive(Deserialize)]
        struct Saved {
            track: Track,
        }
        self.pages::<Saved>("/me/tracks", &[("limit", "50")], &mut |items, total| {
            f(items.into_iter().map(|s| s.track).collect(), total)
        })
    }

    /// Una página al azar de "Canciones que te gustan".
    pub fn liked_sample(&self) -> Result<Vec<Track>> {
        if let Some(f) = &self.fused {
            return self.ask_both(f, |a| a.liked_sample(), |a, b| pair(weave(a, b), f.prefer));
        }
        if let Some(y) = &self.youtube {
            return y.liked_sample();
        }
        #[derive(Deserialize)]
        struct Saved {
            track: Track,
        }
        let page = |offset: u32| self.get::<Paging<Saved>>("/me/tracks", &[("limit", "50"), ("offset", &offset.to_string())]);
        let first = page(0)?;
        let pages = first.total.unwrap_or(0).div_ceil(50);
        let n = rand::random::<u32>() % pages.max(1);
        let chosen = if n == 0 { first } else { page(n * 50)? };
        Ok(chosen.items.into_iter().map(|s| s.track).collect())
    }

    pub fn followed_artists(&self) -> Result<Vec<Artist>> {
        if let Some(f) = &self.fused {
            return self.ask_both(f, |a| a.followed_artists(), |a, b| weave(a, b));
        }
        if let Some(y) = &self.youtube {
            return y.followed_artists();
        }
        #[derive(Deserialize)]
        struct Wrap {
            artists: Paging<Artist>,
        }
        let mut page: Wrap = self.get("/me/following", &[("type", "artist"), ("limit", "50")])?;
        let mut out = std::mem::take(&mut page.artists.items);
        while let Some(next) = page.artists.next.take() {
            page = self.get(&next, &[])?;
            out.append(&mut page.artists.items);
        }
        Ok(out)
    }

    pub fn saved_shows(&self) -> Result<Vec<Show>> {
        if self.only_youtube() {
            return Ok(Vec::new());
        }
        #[derive(Deserialize)]
        struct Saved {
            show: Show,
        }
        let items: Vec<Saved> = self.get_all("/me/shows", &[("limit", "50")], 500)?;
        Ok(items.into_iter().map(|s| s.show).collect())
    }

    pub fn saved_episodes(&self) -> Result<Vec<Track>> {
        #[derive(Deserialize)]
        struct Saved {
            episode: Track,
        }
        let items: Vec<Saved> = self.get_all("/me/episodes", &[("limit", "50")], 500)?;
        Ok(items.into_iter().map(|s| s.episode.with_show(None)).collect())
    }

    /// `range` = "short_term" (4 semanas) | "medium_term" (6 meses) | "long_term" (1 año)
    pub fn top_tracks(&self, range: &str) -> Result<Vec<Track>> {
        if let Some(y) = self.youtube.as_ref().filter(|_| self.fused.is_none()) {
            return y.history();
        }
        Ok(self.get::<Paging<Track>>("/me/top/tracks", &[("time_range", range), ("limit", "50")])?.items)
    }
    pub fn top_artists(&self, range: &str) -> Result<Vec<Artist>> {
        if let Some(f) = &self.fused {
            return self.ask_both(f, |a| a.top_artists(range), |a, b| once_each(weave(a, b)));
        }
        if let Some(y) = &self.youtube {
            return y.top_artists();
        }
        Ok(self.get::<Paging<Artist>>("/me/top/artists", &[("time_range", range), ("limit", "50")])?.items)
    }

    pub fn saved_albums(&self) -> Result<Vec<AlbumRef>> {
        if let Some(f) = &self.fused {
            return self.ask_both(f, |a| a.saved_albums(), |a, b| weave(a, b));
        }
        if let Some(y) = &self.youtube {
            return y.saved_albums();
        }
        #[derive(Deserialize)]
        struct Saved {
            album: AlbumRef,
        }
        let items: Vec<Saved> = self.get_all("/me/albums", &[("limit", "50")], 500)?;
        Ok(items.into_iter().map(|s| s.album).collect())
    }

    pub fn recently_played(&self) -> Result<Vec<Track>> {
        if let Some(f) = &self.fused {
            return self.ask_both(f, |a| a.recently_played(), |a, b| pair(weave(a, b), f.prefer));
        }
        if let Some(y) = &self.youtube {
            return y.history();
        }
        #[derive(Deserialize)]
        struct Played {
            track: Track,
        }
        let page: Paging<Played> = self.get("/me/player/recently-played", &[("limit", "50")])?;
        // Quitamos duplicados manteniendo el orden.
        let mut seen = std::collections::HashSet::new();
        Ok(page
            .items
            .into_iter()
            .map(|p| p.track)
            .filter(|t| seen.insert(t.uri.clone()))
            .collect())
    }

    /// ¿Están en la biblioteca? Máximo 40 URIs por llamada.
    pub fn are_saved(&self, uris: &[String]) -> Result<Vec<bool>> {
        if self.fused.is_some() {
            // A cada uno lo suyo, y de vuelta a su sitio.
            let (tube, spotify): (Vec<String>, Vec<String>) = uris.iter().cloned().partition(|u| owner(u) == Service::Youtube);
            let mut known = std::collections::HashMap::new();
            for (of, part) in [(Service::Youtube, tube), (Service::Spotify, spotify)] {
                if !part.is_empty() {
                    let v = self.half(of).are_saved(&part)?;
                    known.extend(part.into_iter().zip(v));
                }
            }
            return Ok(uris.iter().map(|u| known.get(u).copied().unwrap_or(false)).collect());
        }
        if let Some(y) = &self.youtube {
            return y.are_saved(uris);
        }
        self.get("/me/library/contains", &[("uris", &uris.join(","))])
    }

    pub fn set_saved(&self, uri: &str, saved: bool) -> Result<()> {
        if let Some(y) = self.tube(uri) {
            return y.set_saved(uri, saved);
        }
        let method = if saved { Method::Put } else { Method::Delete };
        self.send(method, "/me/library", &[("uris", uri)], None)
    }

    // ── Catálogo ──

    pub fn playlist(&self, id: &str) -> Result<Playlist> {
        if let Some(y) = self.tube(id) {
            return y.playlist(id);
        }
        let fields = "id,name,uri,description,images,owner,collaborative,public";
        self.get(&format!("/playlists/{id}"), &[("fields", fields)])
    }

    /// Canciones de una playlist, página a página. `false` si Spotify no deja verlas: le pasa
    /// a algunas de otras personas y a las que hace el propio Spotify.
    pub fn playlist_tracks(&self, id: &str, f: &mut dyn FnMut(Vec<Track>, Option<u32>) -> bool) -> Result<bool> {
        if let Some(y) = self.tube(id) {
            return y.playlist_tracks(id, f).map(|()| true);
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Entry {
            item: Option<Track>,
            track: Option<Track>,
        }
        let r = self.pages::<Entry>(
            &format!("/playlists/{id}/items"),
            &[("limit", "50"), ("additional_types", "track,episode")],
            &mut |entries, total| {
                let tracks = entries
                    .into_iter()
                    .filter_map(|e| e.item.or(e.track))
                    .filter(|t| !t.uri.is_empty())
                    .map(|t| if t.is_episode() { t.with_show(None) } else { t })
                    .collect();
                f(tracks, total)
            },
        );
        match r {
            Ok(()) => Ok(true),
            Err(e) if e.to_string().contains("HTTP 403") || e.to_string().contains("HTTP 404") => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// `on` solo importa si hay dos servicios.
    pub fn create_playlist(&self, on: Service, name: &str, description: &str, public: bool) -> Result<Playlist> {
        if self.fused.is_some() {
            return self.half(on).create_playlist(on, name, description, public);
        }
        if let Some(y) = &self.youtube {
            return y.create_playlist(name, description, public);
        }
        let body = serde_json::json!({ "name": name, "description": description, "public": public });
        let resp = self
            .request(&Method::Post, "/me/playlists", &[], Some(&body), TIMEOUT)?
            .ok_or_else(|| anyhow!("Respuesta vacía"))?;
        Ok(resp.into_json()?)
    }

    pub fn edit_playlist(&self, id: &str, name: &str, description: &str, public: bool) -> Result<()> {
        if let Some(y) = self.tube(id) {
            return y.edit_playlist(id, name, description, public);
        }
        let mut body = serde_json::json!({ "name": name, "public": public });
        // Spotify rechaza una descripción vacía.
        if !description.is_empty() {
            body["description"] = Value::from(description);
        }
        self.send(Method::Put, &format!("/playlists/{id}"), &[], Some(body))
    }

    /// Playlists que propone el servicio en su portada. Spotify ya no las da.
    pub fn suggestions(&self) -> Vec<Playlist> {
        self.youtube.as_ref().and_then(|y| y.suggestions().ok()).unwrap_or_default()
    }

    /// Elimina una playlist propia. En Spotify consiste en dejar de seguirla.
    pub fn delete_playlist(&self, uri: &str) -> Result<()> {
        match self.tube(uri) {
            Some(y) => y.delete_playlist(uri.rsplit(':').next().unwrap_or("")),
            None => self.set_saved(uri, false),
        }
    }

    pub fn set_playlist_image(&self, id: &str, jpeg: &[u8]) -> Result<()> {
        if let Some(y) = self.tube(id) {
            return y.set_playlist_image(id, jpeg);
        }
        use base64::Engine;
        let body = base64::engine::general_purpose::STANDARD.encode(jpeg);
        self.send(Method::Put, &format!("/playlists/{id}/images"), &[], Some(Value::String(body)))
    }

    pub fn add_to_playlist(&self, id: &str, uris: &[String]) -> Result<()> {
        if let Some(y) = self.tube(id) {
            return y.add_to_playlist(id, uris);
        }
        for chunk in uris.chunks(100) {
            self.send(Method::Post, &format!("/playlists/{id}/items"), &[], Some(serde_json::json!({ "uris": chunk })))?;
        }
        Ok(())
    }

    pub fn remove_from_playlist(&self, id: &str, uri: &str) -> Result<()> {
        if let Some(y) = self.tube(id) {
            return y.remove_from_playlist(id, uri);
        }
        let body = serde_json::json!({ "items": [{ "uri": uri }] });
        self.send(Method::Delete, &format!("/playlists/{id}/items"), &[], Some(body))
    }

    /// Mueve la canción `from` para que quede justo antes de la que ahora está en `before`.
    pub fn move_in_playlist(&self, id: &str, from: usize, before: usize) -> Result<()> {
        if let Some(y) = self.tube(id) {
            return y.move_in_playlist(id, from, before);
        }
        let body = serde_json::json!({ "range_start": from, "insert_before": before });
        self.send(Method::Put, &format!("/playlists/{id}/items"), &[], Some(body))
    }

    pub fn show(&self, id: &str) -> Result<Show> {
        self.get(&format!("/shows/{id}"), &[])
    }

    pub fn show_episodes(&self, show: &Show, f: &mut dyn FnMut(Vec<Track>, Option<u32>) -> bool) -> Result<()> {
        self.pages::<Option<Track>>(&format!("/shows/{}/episodes", show.id), &[("limit", "50")], &mut |items, total| {
            f(items.into_iter().flatten().map(|t| t.with_show(Some(show))).collect(), total)
        })
    }

    pub fn album(&self, id: &str) -> Result<(AlbumRef, Vec<Track>)> {
        if let Some(y) = self.tube(id) {
            return y.album(id);
        }
        #[derive(Deserialize)]
        struct Full {
            #[serde(flatten)]
            album: AlbumRef,
            #[serde(default)]
            tracks: Paging<Track>,
        }
        let mut full: Full = self.get(&format!("/albums/{id}"), &[])?;
        let mut tracks = std::mem::take(&mut full.tracks.items);
        let mut next = full.tracks.next.take();
        while let Some(url) = next {
            let mut page: Paging<Track> = self.get(&url, &[])?;
            tracks.append(&mut page.items);
            next = page.next;
        }
        Ok((full.album, tracks))
    }

    pub fn artist(&self, id: &str) -> Result<Artist> {
        if let Some(y) = self.tube(id) {
            return y.artist(id);
        }
        self.get(&format!("/artists/{id}"), &[])
    }

    pub fn artist_albums(&self, id: &str) -> Result<Vec<AlbumRef>> {
        if let Some(y) = self.tube(id) {
            return y.artist_albums(id);
        }
        self.get_all(
            &format!("/artists/{id}/albums"),
            &[("include_groups", "album,single,compilation"), ("limit", "10")],
            150,
        )
    }

    /// Canciones destacadas de un artista. Spotify retiró "top tracks" en 2026; la búsqueda
    /// por artista ordena por relevancia y da un resultado muy parecido.
    pub fn artist_popular(&self, artist: &Artist) -> Result<Vec<Track>> {
        if let Some(y) = self.tube(&artist.uri) {
            return y.artist_popular(&artist.id);
        }
        let mut t = self.search_artist(&artist.name)?;
        t.retain(|t| t.artists.iter().any(|a| a.uri == artist.uri));
        Ok(t)
    }

    /// Como `artist_popular`, sabiendo solo el nombre.
    pub fn tracks_by(&self, name: &str) -> Result<Vec<Track>> {
        if let Some(f) = &self.fused {
            return self.ask_both(f, |a| a.tracks_by(name), |a, b| pair(weave(a, b), f.prefer));
        }
        if let Some(y) = &self.youtube {
            return y.tracks_by(name);
        }
        let mut t = self.search_artist(name)?;
        t.retain(|t| t.artists.iter().any(|a| a.name.to_lowercase() == name.to_lowercase()));
        Ok(t)
    }

    fn search_artist(&self, name: &str) -> Result<Vec<Track>> {
        let q = format!("artist:\"{}\"", name.replace('"', " "));
        let r: SearchResults = self.get("/search", &[("q", &q), ("type", "track"), ("limit", "10")])?;
        Ok(r.tracks.map(|p| p.items).unwrap_or_default())
    }

    /// `types` separados por comas. Spotify devuelve como mucho 10 por tipo y página.
    pub fn search(&self, q: &str, types: &str, offset: usize) -> Result<SearchResults> {
        if let Some(f) = &self.fused {
            return self.ask_both(f, |a| a.search(q, types, offset), |a, b| fusion::results(a, b, f.prefer));
        }
        if let Some(y) = &self.youtube {
            return y.search(q, types, offset > 0);
        }
        let offset = offset.to_string();
        let mut params = vec![("q", q), ("type", types), ("limit", "10"), ("offset", offset.as_str())];
        // Solo tiene sentido al buscar de todo a la vez.
        if types.contains(',') {
            params.push(("best_match", "true"));
        }
        let mut r: SearchResults = self.get("/search", &params)?;
        if let Some(e) = &mut r.episodes {
            for t in e.items.iter_mut().flatten() {
                *t = std::mem::take(t).with_show(None);
            }
        }
        Ok(r)
    }

    // ── Para el reproductor ──

    /// Datos de canciones sueltas, en el mismo orden. Falta la que ya no exista.
    pub fn songs(&self, uris: &[String]) -> Result<Vec<Track>> {
        let mut out = Vec::new();
        // Seguidas del mismo servicio, juntas.
        for part in uris.chunk_by(|a, b| owner(a) == owner(b)) {
            match self.tube(&part[0]) {
                Some(y) => out.extend(y.tracks(part)?),
                None => {
                    for u in part {
                        let (kind, id) = (if is_song(u) { "tracks" } else { "episodes" }, u.rsplit(':').next().unwrap_or(""));
                        match self.get::<Track>(&format!("/{kind}/{id}"), &[]) {
                            Ok(t) => out.push(t.with_show(None)),
                            Err(e) if e.to_string().starts_with("HTTP 404") => {}
                            Err(e) => return Err(e),
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Las canciones de una playlist, un álbum o un artista, según van llegando: `f` recibe el
    /// nombre y cada tanda. `false` si el servicio no deja verlas.
    pub fn context(&self, uri: &str, f: &mut dyn FnMut(&str, Vec<Track>)) -> Result<bool> {
        if let Some(y) = self.tube(uri) {
            let (name, tracks) = y.context(uri)?;
            f(&name, tracks);
            return Ok(true);
        }
        let id = uri.rsplit(':').next().unwrap_or("");
        match uri.split(':').nth(1) {
            Some("album") => {
                let (album, mut tracks) = self.album(id)?;
                tracks.iter_mut().for_each(|t| t.album = Some(album.clone()));
                f(&album.name, tracks);
            }
            Some("artist") => {
                let a = self.artist(id)?;
                f(&a.name, self.artist_popular(&a)?);
            }
            Some("playlist") => {
                let name = self.playlist(id)?.name;
                return self.playlist_tracks(id, &mut |t, _| {
                    f(&name, t);
                    true
                });
            }
            Some("show") => {
                let show = self.show(id)?;
                self.show_episodes(&show, &mut |t, _| {
                    f(&show.name, t);
                    true
                })?;
            }
            _ if uri.ends_with(":collection") => self.half(Service::Spotify).liked_tracks(&mut |t, _| {
                f("Canciones que te gustan", t);
                true
            })?,
            _ => f("", self.songs(&[uri.to_owned()])?),
        }
        Ok(true)
    }

    /// La misma canción en el otro servicio, o las que más se le parecen.
    pub fn equivalent(&self, t: &Track, on: Service) -> Result<Match> {
        if let Some(twin) = t.twin.as_ref().filter(|u| owner(u) == on) {
            return Ok(Match::Same(twin.clone()));
        }
        let who = t.artists.first().map_or("", |a| a.name.as_str());
        let mut found = self.half(on).search(&format!("{} {who}", t.name), "track", 0)?.tracks.map(|p| p.items).unwrap_or_default();
        if let Some(same) = found.iter().find(|f| fusion::same_song(f, t)) {
            return Ok(Match::Same(same.uri.clone()));
        }
        found.truncate(5);
        Ok(Match::Maybe(found))
    }

    /// Música parecida para seguir cuando se acaba lo elegido. Sale de YouTube Music, que es
    /// quien la ofrece.
    pub fn radio(&self, t: &Track) -> Result<Vec<Track>> {
        let Some(y) = &self.youtube else { return Ok(Vec::new()) };
        if owner(&t.uri) == Service::Youtube {
            return y.radio(&t.uri);
        }
        match self.equivalent(t, Service::Youtube)? {
            Match::Same(uri) => y.radio(&uri),
            Match::Maybe(list) => list.first().map_or(Ok(Vec::new()), |f| y.radio(&f.uri)),
        }
    }

    // ── Reproducción (Spotify Connect) ──

    pub fn devices(&self) -> Result<Vec<Device>> {
        #[derive(Deserialize)]
        struct Devices {
            devices: Vec<Device>,
        }
        Ok(self.get::<Devices>("/me/player/devices", &[])?.devices)
    }

    pub fn find_device(&self, name: &str) -> Result<Option<String>> {
        Ok(self
            .devices()?
            .into_iter()
            .find(|d| d.name.eq_ignore_ascii_case(name))
            .and_then(|d| d.id))
    }

    pub fn playback(&self) -> Result<Option<PlaybackState>> {
        match self.request(&Method::Get, "/me/player", &[("additional_types", "track,episode")], None, TIMEOUT)? {
            Some(resp) => {
                let mut s: PlaybackState = resp.into_json()?;
                s.item = s.item.map(|t| if t.is_episode() { t.with_show(None) } else { t });
                Ok(Some(s))
            }
            None => Ok(None),
        }
    }

    pub fn play_queue(&self) -> Result<Vec<Track>> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Q {
            queue: Vec<Track>,
        }
        let q: Q = self.get("/me/player/queue", &[])?;
        Ok(q.queue.into_iter().map(|t| if t.is_episode() { t.with_show(None) } else { t }).collect())
    }

    /// Inicia reproducción. `context_uri` = álbum/playlist; `uris` = lista suelta de
    /// canciones; `offset_uri` = canción por la que empezar.
    pub fn play(
        &self,
        device_id: Option<&str>,
        context_uri: Option<&str>,
        uris: Option<&[String]>,
        offset_uri: Option<&str>,
        position_ms: u64,
    ) -> Result<()> {
        let mut body = serde_json::Map::new();
        if let Some(c) = context_uri {
            body.insert("context_uri".into(), Value::from(c));
        }
        if let Some(u) = uris {
            body.insert("uris".into(), Value::from(u.to_vec()));
        }
        if let Some(o) = offset_uri {
            body.insert("offset".into(), serde_json::json!({ "uri": o }));
        }
        if position_ms > 0 {
            body.insert("position_ms".into(), Value::from(position_ms));
        }
        let q: Vec<(&str, &str)> = device_id.map(|d| vec![("device_id", d)]).unwrap_or_default();
        self.send(Method::Put, "/me/player/play", &q, Some(Value::Object(body)))
    }

    pub fn shuffle_on(&self, device_id: Option<&str>, on: bool) -> Result<()> {
        let mut q = vec![("state", if on { "true" } else { "false" })];
        q.extend(device_id.map(|d| ("device_id", d)));
        self.send(Method::Put, "/me/player/shuffle", &q, None)
    }

    pub fn resume(&self) -> Result<()> {
        self.send(Method::Put, "/me/player/play", &[], None)
    }
    pub fn pause(&self) -> Result<()> {
        self.send(Method::Put, "/me/player/pause", &[], None)
    }
    pub fn next(&self) -> Result<()> {
        self.send(Method::Post, "/me/player/next", &[], None)
    }
    pub fn previous(&self) -> Result<()> {
        self.send(Method::Post, "/me/player/previous", &[], None)
    }
    pub fn seek(&self, ms: u64) -> Result<()> {
        self.send(Method::Put, "/me/player/seek", &[("position_ms", &ms.to_string())], None)
    }
    pub fn volume(&self, pct: u8) -> Result<()> {
        self.send(Method::Put, "/me/player/volume", &[("volume_percent", &pct.to_string())], None)
    }
    pub fn shuffle(&self, on: bool) -> Result<()> {
        self.shuffle_on(None, on)
    }
    /// `state` = "off" | "context" | "track"
    pub fn repeat(&self, state: &str) -> Result<()> {
        self.send(Method::Put, "/me/player/repeat", &[("state", state)], None)
    }
    pub fn queue(&self, uri: &str) -> Result<()> {
        self.send(Method::Post, "/me/player/queue", &[("uri", uri)], None)
    }
    pub fn transfer(&self, device_id: &str, play: bool) -> Result<()> {
        let body = serde_json::json!({ "device_ids": [device_id], "play": play });
        self.send(Method::Put, "/me/player", &[], Some(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Servidor que contesta con cada respuesta por orden (la última se repite).
    fn server(answers: Vec<&'static str>) -> (Api, Arc<AtomicUsize>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).unwrap_or(0) > 2 {
                    line.clear();
                }
                let n = count.fetch_add(1, Ordering::SeqCst);
                let _ = s.write_all(answers[n.min(answers.len() - 1)].as_bytes());
            }
        });
        let mut api = Api::new("x".into(), Tokens { expires_at: u64::MAX, ..Default::default() });
        api.base = base;
        (api, hits)
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 11\r\n\r\n{\"id\":\"yo\"}";
    const CUT: &str = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 11\r\n\r\n{\"id\"";
    const DOWN: &str = "HTTP/1.1 503 X\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
    const GONE: &str = "HTTP/1.1 404 X\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
    const BUSY: &str = "HTTP/1.1 429 X\r\nRetry-After: 3600\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";

    #[test]
    fn insists_on_passing_failures() {
        // Caído, respuesta cortada a medias, conexión cerrada sin contestar y por fin bien.
        let (api, hits) = server(vec![DOWN, CUT, "", OK]);
        assert_eq!(api.patient(|| true).me().unwrap().id, "yo");
        assert!(hits.load(Ordering::SeqCst) >= 4);
    }

    #[test]
    fn does_not_insist_when_useless() {
        for (answer, text) in [(GONE, "HTTP 404"), (BUSY, "3600")] {
            let (api, hits) = server(vec![answer]);
            assert!(api.patient(|| true).me().unwrap_err().to_string().contains(text));
            assert_eq!(hits.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn best_match_never_breaks_a_search() {
        let read = |best: &str| serde_json::from_str::<SearchResults>(&format!(r#"{{"tracks":{{"items":[{{"name":"a"}}]}}{best}}}"#)).unwrap();
        let track = r#","best_match":{"items":[{"name":"Sol","uri":"spotify:track:1","artists":[{"name":"Lía"},{"name":"Teo"}],"album":{"images":[{"url":"u","width":640}]}}]}"#;
        let b = read(track).best.unwrap();
        assert_eq!((b.title.as_str(), b.detail.as_str(), b.image.as_deref()), ("Sol", "Canción · Lía, Teo", Some("u")));
        // Sin él, vacío o con algo que no conocemos, el resto llega igual.
        for odd in ["", r#","best_match":null"#, r#","best_match":{"items":[]}"#, r#","best_match":{"items":[{"name":"x","uri":"spotify:audiobook:1"}]}"#, r#","best_match":7"#] {
            let r = read(odd);
            assert_eq!((r.best, r.tracks.unwrap().items.len()), (None, 1), "{odd}");
        }
    }

    #[test]
    fn stops_when_nobody_waits() {
        let (api, hits) = server(vec![DOWN]);
        assert!(api.patient(|| false).me().is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        // Sin paciencia (sondeos, controles) solo se intenta una vez.
        assert!(api.me().is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }
}
