//! El reproductor de YouTube Music: la cola y lo que suena.
//!
//! Entiende las mismas órdenes que Soloist y cuenta lo mismo que él, así que a la interfaz le
//! da igual cuál de los dos hay detrás. Un hilo reparte órdenes y escribe el sonido; lo que
//! depende de la red (buscar una canción, saltar dentro de ella) va en hilos cortos, para que
//! los controles respondan siempre. La canción siguiente se prepara antes de que haga falta y
//! entra sin hueco.
//!
//! Con los dos servicios juntos la cola también es esta: las canciones de Spotify se le piden a
//! Soloist (`partner.rs`) cuando les toca. Si en Spotify se elige algo desde fuera (un teléfono,
//! o una lista que no se deja leer), el motor se aparta y solo pasa recados (`through`).

use super::catalog::Catalog;
use super::decode::Decoder;
use super::source::Remote;
use crate::api::{self, AlbumRef, Api, ArtistRef, Image, Track};
use crate::audio::{fall, rise, Branch, Direct};
use crate::config::Service;
use crate::fusion::owner;
use crate::partner::{Heard, Partner};
use crate::soloist::{Entity, SoloistCommand as Do, SoloistEvent as Event};
use crate::wasapi::{self, Frame, Output};
use anyhow::{anyhow, Result};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Cuánto sonido se tiene ya escrito, en ms: poco, para que el volumen responda al momento.
const FILL: u64 = 110;
/// A falta de esto para acabar se prepara la siguiente.
const PREPARE_MS: u64 = 25_000;
/// Canciones seguidas que pueden fallar antes de parar.
const MAX_FAILS: u32 = 3;
const SHOWN: usize = 50;
/// Escuchado de verdad, no de pasada: entonces se apunta en el historial.
const HEARD_MS: u64 = 10_000;
/// Una canción de Spotify que cambia sola faltándole menos de esto es que se acabó.
const ENDING_MS: u64 = 4_000;
/// Lo mismo si pasó a otra: con su propio crossfade se adelanta hasta 12 s.
const CROSSING_MS: u64 = 13_000;
/// Lo que suele tardar Soloist en empezar una canción: se le pide con esa ventaja.
const HIS_LAG_MS: u64 = 900;
/// Con menos que esto por delante ya no merece la pena mezclar.
const TOO_SHORT_MS: u64 = 400;
/// Callar a Soloist no es inmediato: su volumen no vuelve hasta que pasa esto.
const HUSH_MS: u64 = 500;
/// Se corta esto antes del final para que Spotify no llegue a poner otra por su cuenta.
const TAIL_MS: u64 = 60;

/// Qué reproducir.
#[derive(Clone, Default)]
pub struct Request {
    /// Playlist, álbum o artista. Si falta, suenan `uris`.
    pub context: Option<String>,
    pub uris: Vec<String>,
    pub offset: Option<String>,
    pub shuffle: Option<bool>,
    pub position_ms: u64,
    /// Lo que ya se sabe de esas canciones.
    pub tracks: Vec<Track>,
    /// `uris` es el contexto entero: no hay que pedirlo.
    pub whole: bool,
    /// Al acabarse, parar en vez de seguir con música parecida.
    pub alone: bool,
}

enum In {
    Load(Request),
    Do(Do),
    Even(bool),
    /// Segundos de crossfade; 0 lo apaga.
    Cross(u8),
    Quit,
    /// Lo que devuelven los hilos cortos. El número dice a qué petición responden.
    /// Un trozo de la lista y si es el último.
    List(u64, Result<(String, Vec<Track>)>, bool),
    /// Spotify no deja ver la lista: que la lleve él.
    Hidden(u64, String),
    Link(u32, Option<Sender<Do>>),
    Spotify(u32, Event),
    Queued(Result<Vec<Track>>),
    Radio(u64, Vec<Track>),
    Opened(u64, String, Result<Deck>),
}

pub struct Engine {
    to: Sender<In>,
    thread: Option<JoinHandle<()>>,
    catalog: Arc<Catalog>,
    links: std::cell::Cell<u32>,
}

impl Engine {
    pub fn start(api: &Api, catalog: Arc<Catalog>, sound: Direct, volume: u8, even: bool, events: Sender<Event>, repaint: impl Fn() + Send + 'static) -> Self {
        let (to, from) = channel();
        let (me, c, api) = (to.clone(), catalog.clone(), api.clone());
        let thread = std::thread::Builder::new().name("youtube".into()).spawn(move || {
            wasapi::init();
            let emit = Box::new(move |e| {
                let _ = events.send(e);
                repaint();
            });
            Player::new(api, c, me, sound, volume, even, emit).run(&from);
        });
        // Preparar el reproductor de la web tarda la primera vez: que no espere la primera canción.
        let c = catalog.clone();
        std::thread::spawn(move || c.warm_up());
        Self { to, thread: thread.ok(), catalog, links: Default::default() }
    }

    /// Une a Soloist: `to` son sus órdenes y `from` lo que cuenta. `tell` se entera también.
    pub fn link(&self, to: Sender<Do>, from: Receiver<Event>, tell: impl Fn(Event) + Send + 'static) {
        let n = self.links.get() + 1;
        self.links.set(n);
        let _ = self.to.send(In::Link(n, Some(to)));
        let me = self.to.clone();
        std::thread::spawn(move || {
            for e in from {
                tell(e.clone());
                if me.send(In::Spotify(n, e)).is_err() {
                    return;
                }
            }
        });
    }

    pub fn unlink(&self) {
        self.links.set(self.links.get() + 1);
        let _ = self.to.send(In::Link(self.links.get(), None));
    }

    pub fn plays_from(&self, catalog: &Arc<Catalog>) -> bool {
        Arc::ptr_eq(&self.catalog, catalog)
    }

    pub fn load(&self, r: Request) {
        let _ = self.to.send(In::Load(r));
    }

    pub fn send(&self, c: Do) {
        let _ = self.to.send(In::Do(c));
    }

    /// Igualar el volumen entre canciones.
    pub fn set_even(&self, on: bool) {
        let _ = self.to.send(In::Even(on));
    }

    pub fn set_cross(&self, seconds: u8) {
        let _ = self.to.send(In::Cross(seconds));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.to.send(In::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

// ── La cola ──

/// Lo que va a sonar. `queue` (añadidas a mano) pasa delante de la lista.
#[derive(Default)]
struct Line {
    tracks: Vec<Track>,
    /// Orden en el que suenan: el natural o el aleatorio.
    order: Vec<usize>,
    at: usize,
    queue: VecDeque<Track>,
    /// La que suena vino de `queue`.
    guest: Option<Track>,
    shuffle: bool,
    repeat: String,
}

impl Line {
    fn new() -> Self {
        Self { repeat: "off".into(), ..Default::default() }
    }

    fn current(&self) -> Option<&Track> {
        self.guest.as_ref().or_else(|| self.tracks.get(*self.order.get(self.at)?))
    }

    /// Cambia la lista. Si `start` está en ella, se empieza por ahí.
    fn set(&mut self, tracks: Vec<Track>, start: Option<&str>) {
        let first = start.and_then(|u| tracks.iter().position(|t| t.uri == u));
        self.tracks = tracks;
        self.guest = None;
        self.arrange(first);
    }

    fn arrange(&mut self, first: Option<usize>) {
        self.order = (0..self.tracks.len()).collect();
        self.at = first.unwrap_or(0);
        if self.shuffle {
            use rand::seq::SliceRandom;
            self.order.shuffle(&mut rand::thread_rng());
            // La elegida suena ya; las demás, en cualquier orden.
            if let Some(p) = first.and_then(|f| self.order.iter().position(|i| *i == f)) {
                self.order.swap(0, p);
            }
            self.at = 0;
        }
    }

    fn set_shuffle(&mut self, on: bool) {
        if self.shuffle != on {
            self.shuffle = on;
            let now = self.order.get(self.at).copied();
            self.arrange(now);
        }
    }

    /// La que viene, sin moverse, y su sitio en `order` (ninguno si sale de `queue`).
    fn peek(&self) -> Option<(Option<usize>, &Track)> {
        if let Some(t) = self.queue.front() {
            return Some((None, t));
        }
        let next = if self.at + 1 < self.order.len() { self.at + 1 } else if self.repeat == "context" && !self.order.is_empty() { 0 } else { return None };
        Some((Some(next), self.tracks.get(self.order[next])?))
    }

    fn next(&mut self) -> bool {
        match self.peek().map(|p| p.0) {
            Some(Some(i)) => {
                self.guest = None;
                self.at = i;
                true
            }
            Some(None) => {
                self.guest = self.queue.pop_front();
                true
            }
            None => false,
        }
    }

    fn prev(&mut self) {
        // De una añadida se vuelve a la de la lista que sonaba antes.
        if self.guest.take().is_none() {
            self.at = self.at.saturating_sub(1);
        }
    }

    fn append(&mut self, more: Vec<Track>) {
        let known: std::collections::HashSet<&str> = self.tracks.iter().map(|t| t.uri.as_str()).collect();
        let more: Vec<Track> = more.into_iter().filter(|t| !known.contains(t.uri.as_str())).collect();
        self.order.extend(self.tracks.len()..self.tracks.len() + more.len());
        self.tracks.extend(more);
    }

    /// Llega más de la misma lista: en aleatorio se reparte entre lo que queda por sonar.
    fn grow(&mut self, more: Vec<Track>) {
        let had = self.order.len();
        self.append(more);
        if self.shuffle && self.order.len() > had {
            use rand::seq::SliceRandom;
            let from = (self.at + 1).min(self.order.len());
            self.order[from..].shuffle(&mut rand::thread_rng());
        }
    }

    fn event(&self) -> Event {
        let of = |i: &usize| self.tracks.get(*i).map(entity);
        let done = if self.guest.is_some() { self.at + 1 } else { self.at }.min(self.order.len());
        let rest = (self.at + 1).min(self.order.len());
        Event::Queue {
            previous: self.order[done.saturating_sub(SHOWN)..done].iter().filter_map(of).collect(),
            upcoming: self.queue.iter().map(entity).chain(self.order[rest..].iter().filter_map(of)).take(SHOWN).collect(),
        }
    }
}

fn entity(t: &Track) -> Entity {
    Entity {
        uri: t.uri.clone(),
        name: t.name.clone(),
        artists: api::artist_names(&t.artists),
        artist_links: t.artists.iter().map(|a| (a.name.clone(), a.uri.clone())).collect(),
        album: t.album.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
        album_uri: t.album.as_ref().map(|a| a.uri.clone()).unwrap_or_default(),
        cover: t.cover(64),
        cover_large: t.cover(500),
        duration_ms: t.duration_ms,
    }
}

/// Al revés: lo que contó Soloist, como canción de la cola.
fn track_of(e: &Entity) -> Track {
    let image = |url: &Option<String>, width| url.clone().map(|url| Image { url, width: Some(width) });
    let named = |(name, uri): &(String, String)| ArtistRef { name: name.clone(), uri: uri.clone() };
    let mut artists: Vec<ArtistRef> = e.artist_links.iter().map(named).collect();
    if artists.is_empty() && !e.artists.is_empty() {
        artists.push(named(&(e.artists.clone(), String::new())));
    }
    Track {
        id: e.uri.rsplit(':').next().map(str::to_owned),
        uri: e.uri.clone(),
        name: e.name.clone(),
        artists,
        duration_ms: e.duration_ms,
        album: Some(AlbumRef {
            name: e.album.clone(),
            uri: e.album_uri.clone(),
            images: Some(image(&e.cover, 64).into_iter().chain(image(&e.cover_large, 640)).collect()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn from_spotify(uri: &str) -> bool {
    owner(uri) == Service::Spotify
}

// ── Lo que suena ──

/// Una canción abierta y lista para sonar.
struct Deck {
    decoder: Decoder,
    gain: f32,
    length_ms: Option<u64>,
    report: Option<String>,
    /// Punto en el que se empezó a escribir y lo escrito desde entonces.
    from_ms: u64,
    written: u64,
    /// Entra poco a poco durante estos ms.
    rise: u64,
}

impl Deck {
    /// Por dónde va lo escrito.
    fn at(&self) -> u64 {
        self.from_ms + self.written * 1000 / self.decoder.rate as u64
    }
}

/// La canción de YouTube que se va mientras entra otra. Tiene su propia salida: Windows las suma.
struct Leaving {
    deck: Deck,
    output: Option<Output>,
    sound: Branch,
    gain: f32,
    /// Desde dónde y en cuánto se apaga. Ninguno: espera a que empiece la otra.
    fade: Option<(u64, u64)>,
    over: bool,
}

fn open(catalog: &Catalog, uri: &str, at_ms: u64) -> Result<Deck> {
    let id = uri.rsplit(':').next().unwrap_or("");
    let start = |fresh: bool| -> Result<Deck> {
        if fresh {
            catalog.reconnect();
        }
        let s = catalog.stream(id)?;
        let mut decoder = Decoder::open(Remote::open(s.url, s.size, catalog.client()?.agent))?;
        if at_ms > 0 {
            decoder.seek(at_ms)?;
        }
        Ok(Deck { decoder, gain: s.gain, length_ms: s.length_ms, report: s.report, from_ms: at_ms, written: 0, rise: 0 })
    };
    // Si la web cambió de reproductor, la dirección no vale hasta volver a leerla.
    start(false).or_else(|e| {
        let text = e.to_string();
        let final_answer = text.contains("Premium") || text.contains("no deja") || e.is::<super::session::Offline>() || text.starts_with(super::session::EXPIRED);
        if final_answer { Err(e) } else { start(true) }
    })
}

const NOT_READY: &str = "El reproductor de Spotify no está listo. Míralo en Ajustes.";

struct Player {
    api: Api,
    /// Soloist, si los servicios están juntos y él en marcha.
    partner: Option<Partner>,
    link: u32,
    /// Manda Soloist: aquí solo se pasan recados.
    through: bool,
    /// Otro dispositivo se llevó la canción de Spotify que sonaba.
    away: bool,
    /// Último «este PC tiene la música» que se contó.
    told: Option<bool>,
    /// Lo último que contó Soloist: la canción, de dónde sale y lo que viene.
    seen: (Entity, Entity, Vec<Entity>),
    known: HashMap<String, Track>,
    /// Lo que va llegando de una lista.
    gathered: Vec<Track>,
    catalog: Arc<Catalog>,
    me: Sender<In>,
    sound: Direct,
    emit: Box<dyn Fn(Event)>,
    line: Line,
    context: Entity,
    volume: u8,
    even: bool,
    /// Lo que dura el crossfade, en ms.
    cross: u64,
    leaving: Option<Leaving>,
    /// Soloist se está apagando mientras entra una de YouTube: cuándo callarlo.
    bowing: Option<Instant>,
    /// Soloist espera en silencio a que empiece su canción, para entrar en estos ms.
    veiled: Option<u64>,

    playing: bool,
    deck: Option<Deck>,
    /// La siguiente, ya abierta.
    ready: Option<(String, Deck)>,
    /// Número de la última petición de cada clase; las respuestas de otras se tiran.
    ticket: u64,
    opening: Option<(u64, u64)>,
    preparing: Option<(u64, String)>,
    listing: Option<(u64, Option<String>)>,
    tuning: Option<u64>,
    /// Canción de la que ya se pidió música parecida.
    tuned: String,
    alone: bool,
    /// Se acabó la lista y se espera a la radio para seguir.
    waiting: bool,
    /// Hay que abrir la actual en este punto, cuando no queden órdenes por leer.
    wanted: Option<u64>,
    /// Por dónde seguir si se paró sin canción abierta.
    resume: u64,
    fails: u32,
    stalled: bool,

    output: Option<(Output, u32)>,
    device: Option<String>,
    looked: Instant,
    /// Todo lo escrito en la salida, y el pico de cada trozo que aún no ha sonado.
    total: u64,
    peaks: VecDeque<(u64, Frame)>,
    buf: Vec<Frame>,
}

impl Player {
    fn new(api: Api, catalog: Arc<Catalog>, me: Sender<In>, sound: Direct, volume: u8, even: bool, emit: Box<dyn Fn(Event)>) -> Self {
        Self {
            through: api.is_fused(),
            api,
            partner: None,
            link: 0,
            away: false,
            told: None,
            seen: Default::default(),
            known: HashMap::new(),
            gathered: Vec::new(),
            catalog, me, sound, emit, volume, even,
            line: Line::new(),
            context: Entity::default(),
            cross: 0,
            leaving: None,
            bowing: None,
            veiled: None,
            playing: false,
            deck: None,
            ready: None,
            ticket: 0,
            opening: None,
            preparing: None,
            listing: None,
            tuning: None,
            tuned: String::new(),
            alone: false,
            waiting: false,
            wanted: None,
            resume: 0,
            fails: 0,
            stalled: false,
            output: None,
            device: None,
            looked: Instant::now(),
            total: 0,
            peaks: VecDeque::new(),
            buf: Vec::with_capacity(4096),
        }
    }

    fn run(mut self, from: &Receiver<In>) {
        self.sound.take_over(!self.through);
        (self.emit)(Event::Connected);
        self.auth();
        (self.emit)(Event::Volume(self.volume));
        loop {
            let busy = self.output.is_some() || self.leaving.is_some() || self.bowing.is_some() || self.playing && self.deck.is_some();
            let nap = if busy { Duration::from_millis(12) } else { self.nap() };
            let mut next = match from.recv_timeout(nap) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            // Primero todas las órdenes: saltar cinco canciones seguidas solo abre la última.
            while let Some(m) = next {
                if matches!(m, In::Quit) {
                    return;
                }
                self.handle(m);
                next = from.try_recv().ok();
            }
            if let Some(at) = self.wanted.take() {
                self.open_current(at);
            }
            self.blend();
            self.feed();
            self.watch();
            self.prepare();
            self.auth();
        }
    }

    /// Cuánto se puede dormir mientras el sonido lo pone Soloist.
    fn nap(&self) -> Duration {
        if !self.playing || self.through || !self.on_spotify() {
            return Duration::from_secs(60);
        }
        let left = self.duration().saturating_sub(self.position());
        // Con crossfade hay que estar atento antes del final.
        let early = if left < self.cross + 2 * HIS_LAG_MS { 50 } else { 500 };
        Duration::from_millis(left.saturating_sub(TAIL_MS).clamp(5, early))
    }

    fn on_spotify(&self) -> bool {
        self.line.current().is_some_and(|t| from_spotify(&t.uri))
    }

    fn duration(&self) -> u64 {
        self.line.current().map_or(0, |t| t.duration_ms)
    }

    /// ¿Está abierta la canción actual, la ponga quien la ponga?
    fn sounding(&self) -> bool {
        if self.on_spotify() { self.partner.as_ref().is_some_and(|p| !p.waiting()) } else { self.deck.is_some() }
    }

    /// Cuenta si la música la tiene este PC. Si no, la app mira qué hace el otro dispositivo.
    fn auth(&mut self) {
        let here = match &self.partner {
            _ if !self.api.is_fused() => true,
            Some(p) if self.through => p.active,
            None if self.through => false,
            _ => self.line.current().is_some() && !self.away,
        };
        if self.told.replace(here) != Some(here) {
            (self.emit)(Event::Auth { logged_in: true, is_active: here });
        }
    }

    // ── Soloist ──

    /// Lo que cuenta Soloist.
    fn hear(&mut self, e: Event) {
        let Some(p) = &mut self.partner else { return };
        let heard = p.hear(&e);
        match &e {
            Event::Track(t) if !t.uri.is_empty() => self.seen.0 = t.clone(),
            Event::Context(c) => self.seen.1 = c.clone(),
            Event::Queue { upcoming, .. } => self.seen.2.clone_from(upcoming),
            Event::Stopped(_) => {
                self.partner = None;
                if self.through || self.on_spotify() {
                    self.stop("");
                }
                return;
            }
            _ => {}
        }
        if self.through {
            return match e {
                Event::Connected | Event::Auth { .. } => {}
                Event::Volume(v) => {
                    self.volume = v;
                    (self.emit)(e);
                }
                e => (self.emit)(e),
            };
        }
        let ours = self.on_spotify();
        match (heard, &e) {
            (Heard::Started, _) if ours => {
                self.fails = 0;
                if let Some(len) = self.veiled.take() {
                    self.sound.move_partner(0.0, 1.0, 0, len);
                    self.dim();
                }
                if !self.playing {
                    // Se pausó mientras cargaba.
                    self.hush();
                }
                self.tell();
            }
            (Heard::Changed { uri, at }, _) if ours => {
                let current = self.line.current().map(|t| t.uri.clone()).unwrap_or_default();
                let due = self.line.repeat != "track" && self.line.peek().is_some_and(|(_, t)| t.uri == uri);
                if uri == current {
                } else if due {
                    self.line.next();
                    self.arrive();
                } else if at + CROSSING_MS >= self.duration() {
                    self.advance();
                } else {
                    self.step_aside();
                }
            }
            (Heard::Playing, _) if ours => {
                // Le dieron a reproducir desde otro sitio.
                self.playing = true;
                self.tell();
            }
            // Se está despidiendo.
            (Heard::Playing, _) if self.bowing.is_some() => {}
            (Heard::Playing, _) => {
                let p = self.partner.as_mut().filter(|p| p.just_hushed());
                match p {
                    Some(p) => p.pause(),
                    // Desde un teléfono han puesto algo en este PC.
                    None => self.step_aside(),
                }
            }
            (Heard::Paused, _) if ours && self.playing => {
                if self.position() + ENDING_MS / 2 >= self.duration() && self.duration() > 0 {
                    self.advance();
                } else {
                    self.playing = false;
                    self.tell();
                }
            }
            (Heard::Gone, _) if ours => {
                self.resume = self.position();
                self.playing = false;
                self.away = true;
                self.tell();
            }
            (_, Event::Quality(_)) if ours => (self.emit)(e),
            (_, Event::Volume(v)) if ours => {
                self.volume = *v;
                (self.emit)(e);
            }
            (_, Event::Error(_)) if ours => (self.emit)(e),
            _ => {}
        }
    }

    /// Lo que suena ya no sale de esta cola: que lo lleve Soloist.
    fn step_aside(&mut self) {
        self.silence();
        self.playing = false;
        self.through = true;
        self.line.set(Vec::new(), None);
        self.line.queue.clear();
        self.sound.take_over(false);
        if let Some(p) = &self.partner {
            p.send(Do::GetState);
            p.send(Do::GetQueue);
        }
    }

    /// Lo contrario: sigue lo que tenía Soloist, pero con la cola de aquí.
    fn adopt(&mut self) {
        let (now, context, next) = std::mem::take(&mut self.seen);
        self.through = false;
        self.away = false;
        if now.uri.is_empty() {
            return;
        }
        let list: Vec<Track> = std::iter::once(&now).chain(&next).map(track_of).collect();
        self.line.shuffle = false;
        self.line.set(list, Some(&now.uri));
        self.context = context;
        self.playing = self.partner.as_ref().is_some_and(Partner::is_running);
    }

    /// Calla a Soloist.
    fn hush(&mut self) {
        if let Some(p) = &mut self.partner {
            p.pause();
        }
    }

    /// Vigila el final de una canción de Spotify, y que empiece la que se le pidió.
    fn watch(&mut self) {
        if self.through || !self.playing || !self.on_spotify() {
            return;
        }
        let duration = self.duration();
        let Some(p) = &mut self.partner else { return };
        if p.gave_up() {
            return self.failed(anyhow!("Spotify tardó demasiado en empezar la canción."), 0);
        }
        if p.waiting() || !p.is_running() || duration == 0 {
            return;
        }
        let at = p.position();
        let next = self.line.peek().map(|(_, t)| &t.uri).filter(|_| self.line.repeat != "track");
        let smooth = next.is_some() && next == p.queued.as_ref();
        if at + TAIL_MS >= duration && (!smooth || at > duration + ENDING_MS) {
            self.advance();
        }
    }

    fn job(&mut self, f: impl FnOnce(&Catalog, u64) -> In + Send + 'static) -> u64 {
        self.ticket += 1;
        let (n, catalog, me) = (self.ticket, self.catalog.clone(), self.me.clone());
        // Las pruebas dan ellas la respuesta: nada sale a internet.
        if !cfg!(test) {
            std::thread::spawn(move || me.send(f(&catalog, n)));
        }
        n
    }

    fn handle(&mut self, m: In) {
        match m {
            In::Quit => {}
            In::Load(r) => self.load(r),
            In::Even(on) => self.even = on,
            In::Cross(s) => self.cross = s.min(12) as u64 * 1000,
            In::Do(c) => self.obey(c),
            In::List(n, r, last) => {
                if self.listing.as_ref().is_none_or(|l| l.0 != n) {
                    return;
                }
                match r {
                    Ok((name, tracks)) => self.piece(name, tracks, last),
                    // Al menos suena lo que ya se tenía.
                    Err(_) if self.line.current().is_some() => self.listing = None,
                    Err(e) => self.stop(&e.to_string()),
                }
            }
            In::Hidden(n, uri) => {
                if self.listing.take_if(|l| l.0 == n).is_none() {
                    return;
                }
                let shuffle = self.line.shuffle;
                match &mut self.partner {
                    Some(p) if p.ready => {
                        p.send(Do::Activate);
                        p.send(Do::Shuffle(shuffle));
                        p.send(Do::Play(Some(uri)));
                        self.step_aside();
                    }
                    _ => self.stop(NOT_READY),
                }
            }
            In::Link(n, to) => {
                self.link = n;
                self.partner = to.map(Partner::new);
                if self.partner.is_none() && self.on_spotify() {
                    self.stop("");
                }
            }
            In::Spotify(n, e) if n == self.link => self.hear(e),
            In::Spotify(..) => {}
            In::Queued(r) => match r {
                Ok(t) => {
                    self.line.queue.extend(t);
                    (self.emit)(self.line.event());
                }
                Err(e) => (self.emit)(Event::Error(e.to_string())),
            },
            In::Radio(n, tracks) => {
                if self.tuning.take_if(|t| *t == n).is_none() {
                    return;
                }
                self.line.append(tracks);
                (self.emit)(self.line.event());
                if std::mem::take(&mut self.waiting) {
                    self.advance();
                }
            }
            In::Opened(n, uri, r) => {
                if self.preparing.take_if(|p| p.0 == n).is_some() {
                    // Si falla, se volverá a intentar cuando le toque.
                    self.ready = r.ok().map(|d| (uri, d));
                    return;
                }
                let Some((_, at)) = self.opening.take_if(|o| o.0 == n) else { return };
                match r {
                    Ok(d) => self.put(d),
                    Err(e) => self.failed(e, at),
                }
            }
        }
    }

    /// Llega un trozo de la lista pedida.
    fn piece(&mut self, name: String, tracks: Vec<Track>, last: bool) {
        let tracks: Vec<Track> = tracks.into_iter().filter(|t| !t.is_local && !t.uri.is_empty()).collect();
        let start = self.listing.as_ref().and_then(|l| l.1.clone());
        if last {
            self.listing = None;
        }
        if self.context.name.is_empty() && !name.is_empty() {
            self.context.name = name;
            (self.emit)(Event::Context(self.context.clone()));
        }
        let has = |l: &[Track], uri: &str| l.iter().any(|t| t.uri == uri);
        self.gathered.extend(tracks.iter().cloned());
        match self.line.current().map(|t| t.uri.clone()) {
            None => {
                let ready = start.as_deref().is_none_or(|s| has(&self.gathered, s)) || last;
                if ready && !self.gathered.is_empty() {
                    self.line.set(self.gathered.clone(), start.as_deref());
                    self.start(0);
                } else if last {
                    self.stop("Aquí no hay nada que se pueda reproducir.");
                }
            }
            Some(_) if self.line.guest.is_some() || self.line.shuffle && self.line.tracks.len() > 1 => self.line.grow(tracks),
            // Ya sonaba la primera mientras llegaba el resto.
            Some(now) if has(&self.gathered, &now) => self.line.set(self.gathered.clone(), Some(&now)),
            Some(_) if last => self.line.append(self.gathered.clone()),
            Some(_) => {}
        }
        if last {
            self.gathered = Vec::new();
        }
        (self.emit)(self.line.event());
    }

    /// Las que ya se conocen, en su orden.
    fn known(&self, uris: &[String]) -> Vec<Track> {
        let find = |u: &String| self.known.get(u).cloned().or_else(|| self.catalog.known(std::slice::from_ref(u)).pop());
        uris.iter().filter_map(find).collect()
    }

    fn obey(&mut self, c: Do) {
        if self.through {
            match (&c, &self.partner) {
                (Do::Play(Some(_)), _) => {}
                // La cola de Soloist no puede con ella: se sigue con la de aquí.
                (Do::AddToQueue(uri), Some(_)) if !from_spotify(uri) => self.adopt(),
                (Do::AddToQueue(_), None) => self.through = false,
                (_, Some(p)) => {
                    if let Do::Volume(v) = c {
                        self.volume = v.min(100);
                    }
                    return p.send(c);
                }
                _ => {}
            }
        }
        match c {
            // Seguir con la que ya es la actual, no empezar otra cola.
            Do::Play(Some(uri)) if self.line.current().is_some_and(|t| t.uri == uri) => {
                self.playing = true;
                self.away = false;
                self.wanted = Some(0);
                self.tell();
            }
            Do::Play(Some(uri)) => self.load(Request { uris: vec![uri], ..Default::default() }),
            Do::Play(None) => {
                if self.line.current().is_none() {
                    return (self.emit)(Event::Status("paused".into()));
                }
                self.playing = true;
                self.away = false;
                if self.on_spotify() {
                    let uri = self.line.current().map_or("", |t| t.uri.as_str());
                    match &mut self.partner {
                        Some(p) if p.has(uri) => p.resume(),
                        Some(p) if p.waiting() => {}
                        _ => {
                            self.fails = 0;
                            self.wanted.get_or_insert(self.resume);
                        }
                    }
                } else if self.deck.is_none() && self.opening.is_none() {
                    self.wanted.get_or_insert(self.resume);
                    self.fails = 0;
                }
                self.tell();
            }
            Do::Pause => {
                self.settle();
                self.playing = false;
                self.waiting = false;
                if self.on_spotify() {
                    self.resume = self.position();
                    self.hush();
                }
                self.tell();
            }
            Do::Next => {
                if self.line.next() {
                    self.start(0);
                } else if self.line.current().is_some() {
                    self.radio(true);
                }
            }
            Do::Prev => {
                self.line.prev();
                self.start(0);
            }
            Do::Seek(ms) => self.seek(ms),
            Do::Volume(v) => {
                self.volume = v.min(100);
                if let Some(p) = &self.partner {
                    p.send(Do::Volume(self.volume));
                }
                (self.emit)(Event::Volume(self.volume));
            }
            Do::Shuffle(on) => {
                self.line.set_shuffle(on);
                self.options();
            }
            Do::Repeat(mode) => {
                self.line.repeat = mode;
                self.options();
            }
            Do::AddToQueue(uri) => match self.known(std::slice::from_ref(&uri)).pop() {
                Some(t) => self.handle(In::Queued(Ok(vec![t]))),
                None => {
                    let api = self.api.clone();
                    self.job(move |_, _| In::Queued(api.songs(&[uri])));
                }
            },
            Do::Activate => {}
            Do::GetQueue => (self.emit)(self.line.event()),
            Do::GetState => {
                if let Some(t) = self.line.current() {
                    (self.emit)(Event::Track(entity(t)));
                    (self.emit)(Event::Context(self.context.clone()));
                    self.tell();
                }
                self.options();
            }
        }
    }

    fn options(&self) {
        (self.emit)(Event::Options { shuffle: self.line.shuffle, repeat: self.line.repeat.clone() });
        (self.emit)(self.line.event());
    }

    /// Cuenta si suena y por dónde va.
    fn tell(&mut self) {
        self.stalled = self.playing && !self.sounding();
        self.say();
    }

    fn say(&self) {
        (self.emit)(Event::Position { position_ms: self.position(), advancing: self.playing });
        (self.emit)(Event::Status(if self.stalled { "buffering" } else if self.playing { "playing" } else { "paused" }.into()));
    }

    fn position(&self) -> u64 {
        if let (true, None, Some(p)) = (self.on_spotify(), self.wanted, &self.partner) {
            let uri = self.line.current().map_or("", |t| t.uri.as_str());
            return if p.waiting() || p.has(uri) { p.position() } else { self.resume };
        }
        match (&self.deck, &self.opening) {
            (Some(d), _) => {
                let pending = self.output.as_ref().and_then(|o| o.0.pending().ok()).unwrap_or(0) as u64;
                d.from_ms + d.written.saturating_sub(pending) * 1000 / d.decoder.rate as u64
            }
            (None, Some((_, at))) => *at,
            _ => self.wanted.unwrap_or(self.resume),
        }
    }

    fn load(&mut self, r: Request) {
        if let Some(on) = r.shuffle {
            self.line.shuffle = on;
        }
        self.playing = true;
        self.through = false;
        self.away = false;
        self.fails = 0;
        self.alone = r.alone;
        self.waiting = false;
        self.tuning = None;
        self.listing = None;
        self.gathered = Vec::new();
        self.known = r.tracks.into_iter().map(|t| (t.uri.clone(), t)).collect();
        self.line.queue.clear();
        self.context = Entity { uri: r.context.clone().unwrap_or_default(), ..Default::default() };
        (self.emit)(Event::Context(self.context.clone()));
        let uris = r.uris.clone();
        // Lo que ya se conoce suena mientras llega la lista entera. En aleatorio hay que tenerla.
        let known = if r.context.is_some() && self.line.shuffle && r.offset.is_none() { if r.whole { self.known(&uris) } else { Vec::new() } } else { self.known(&uris) };
        let enough = known.len() == uris.len() && !uris.is_empty();
        let start = r.offset.clone().or_else(|| uris.first().cloned().filter(|_| !self.line.shuffle));
        self.line.set(known, start.as_deref());
        if self.line.current().is_some() {
            self.start(r.position_ms);
        } else {
            self.silence();
            self.hush();
            self.stalled = true;
            self.say();
        }
        let api = self.api.clone();
        if let Some(c) = r.context.filter(|_| !(r.whole && enough)) {
            let me = self.me.clone();
            let n = self.job(move |_, n| {
                let r = api.patient(|| true).context(&c, &mut |name, t| {
                    let _ = me.send(In::List(n, Ok((name.to_owned(), t)), false));
                });
                match r {
                    Ok(true) => In::List(n, Ok(Default::default()), true),
                    Ok(false) => In::Hidden(n, c),
                    Err(e) => In::List(n, Err(e), true),
                }
            });
            self.listing = Some((n, start));
        } else if !enough {
            let n = self.job(move |_, n| In::List(n, api.songs(&uris).map(|t| (String::new(), t)), true));
            self.listing = Some((n, start));
        }
        self.options();
    }

    /// Deja de sonar en el acto.
    fn silence(&mut self) {
        self.settle();
        self.deck = None;
        self.opening = None;
        self.wanted = None;
        self.output = None;
        self.peaks.clear();
        self.sound.show([0.0; 2]);
    }

    fn stop(&mut self, why: &str) {
        self.silence();
        self.hush();
        self.playing = false;
        self.listing = None;
        self.tell();
        if !why.is_empty() {
            (self.emit)(Event::Error(why.to_owned()));
        }
    }

    /// Pasa a la canción actual de la lista.
    fn start(&mut self, at_ms: u64) {
        let Some(t) = self.line.current() else { return self.stop("") };
        let e = entity(t);
        self.silence();
        // Si la siguiente también es suya, la cambia él sin parar antes.
        if !from_spotify(&e.uri) {
            self.hush();
        }
        self.away = false;
        self.waiting = false;
        self.wanted = Some(at_ms);
        self.resume = 0;
        self.playing = true;
        (self.emit)(Event::Track(e));
        (self.emit)(self.line.event());
        self.tell();
    }

    fn open_current(&mut self, at_ms: u64) {
        let Some(uri) = self.line.current().map(|t| t.uri.clone()) else { return };
        let spotify = from_spotify(&uri);
        self.sound.take_over(!spotify);
        if spotify {
            self.preparing = None;
            let volume = self.volume;
            return match &mut self.partner {
                Some(p) if p.ready => {
                    p.send(Do::Volume(volume));
                    p.cue(&uri, at_ms);
                    self.tell();
                }
                _ => self.failed(anyhow!(NOT_READY), at_ms),
            };
        }
        if self.api.is_fused() {
            (self.emit)(Event::Quality(String::new()));
        }
        if let Some((_, d)) = self.ready.take_if(|r| at_ms == 0 && r.0 == uri) {
            return self.put(d);
        }
        let n = self.job(move |c, n| {
            let r = open(c, &uri, at_ms);
            In::Opened(n, uri, r)
        });
        self.opening = Some((n, at_ms));
        self.preparing = None;
    }

    fn put(&mut self, d: Deck) {
        self.deck = Some(d);
        self.stalled = false;
        self.say();
    }

    fn failed(&mut self, e: anyhow::Error, at: u64) {
        self.fails += 1;
        let offline = e.is::<super::session::Offline>();
        if offline || self.fails >= MAX_FAILS || !self.line.next() {
            // Al darle otra vez, sigue por donde iba.
            self.resume = at;
            return self.stop(&e.to_string());
        }
        (self.emit)(Event::Error(e.to_string()));
        let fails = self.fails;
        self.start(0);
        self.fails = fails;
    }

    fn seek(&mut self, ms: u64) {
        let Some(t) = self.line.current() else { return };
        let ms = if t.duration_ms > 0 { ms.min(t.duration_ms.saturating_sub(500)) } else { ms };
        if from_spotify(&t.uri) {
            match &mut self.partner {
                Some(p) if p.waiting() || p.has(&t.uri) => p.seek(ms),
                _ => self.resume = ms,
            }
            return self.tell();
        }
        let Some(mut d) = self.deck.take() else {
            // Aún se está abriendo: que empiece ya en el sitio nuevo.
            if self.opening.is_some() || self.wanted.is_some() {
                self.opening = None;
                self.wanted = Some(ms);
            }
            return self.tell();
        };
        let uri = t.uri.clone();
        self.settle();
        // Lo ya escrito no debe llegar a oírse.
        self.output = None;
        self.peaks.clear();
        let n = self.job(move |c, n| {
            let r = match d.decoder.seek(ms) {
                Ok(()) => Ok(Deck { from_ms: ms, written: 0, rise: 0, ..d }),
                Err(_) => open(c, &uri, ms),
            };
            In::Opened(n, uri, r)
        });
        self.opening = Some((n, ms));
        self.tell();
    }

    /// Acabó la canción.
    fn advance(&mut self) {
        if self.line.repeat == "track" {
            return self.start(0);
        }
        let from_him = self.on_spotify();
        let ready = self.ready.take().filter(|r| self.line.peek().is_some_and(|(_, t)| t.uri == r.0));
        if !self.line.next() {
            return self.radio(true);
        }
        if from_him && !self.on_spotify() {
            self.hush();
        }
        let Some((_, d)) = ready else {
            // Sin cortar lo que aún queda por oírse.
            self.deck = None;
            self.wanted = Some(0);
            return self.arrive();
        };
        self.sound.take_over(true);
        self.deck = Some(d);
        self.arrive();
    }

    fn arrive(&mut self) {
        if let Some(t) = self.line.current() {
            (self.emit)(Event::Track(entity(t)));
        }
        (self.emit)(self.line.event());
        self.tell();
    }

    /// Pide música parecida a la que suena. Con `wait`, sigue con ella en cuanto llegue.
    fn radio(&mut self, wait: bool) {
        if self.alone {
            if wait {
                self.stop("");
            }
            return;
        }
        let Some(track) = self.line.current().cloned() else { return };
        let uri = track.uri.clone();
        if wait {
            if self.tuned == uri && self.tuning.is_none() {
                // Ya se pidió y no hubo nada: fin.
                self.tuned.clear();
                return self.stop("");
            }
            self.waiting = true;
            self.silence();
            self.hush();
            self.stalled = true;
            self.say();
        }
        if self.tuned != uri {
            self.tuned = uri.clone();
            let api = self.api.clone();
            self.tuning = Some(self.job(move |_, n| In::Radio(n, api.radio(&track).unwrap_or_default())));
        }
    }

    /// Abre la siguiente antes de que haga falta.
    fn prepare(&mut self) {
        if !self.playing || self.through || !self.sounding() {
            return;
        }
        let (duration, spotify) = (self.duration(), self.on_spotify());
        let at = match &self.deck {
            Some(d) if !spotify => d.at(),
            _ => self.position(),
        };
        if duration == 0 || at + PREPARE_MS < duration || self.line.repeat == "track" {
            return;
        }
        let Some(uri) = self.line.peek().map(|(_, t)| t.uri.clone()) else {
            return self.radio(false);
        };
        if from_spotify(&uri) {
            // Va a su cola para que entre sin hueco. Detrás de una de YouTube no se puede.
            if let Some(p) = self.partner.as_mut().filter(|p| spotify && api::is_song(&uri) && p.queued.as_ref() != Some(&uri)) {
                p.queue(&uri);
            }
            return;
        }
        let has = self.ready.as_ref().is_some_and(|r| r.0 == uri) || self.preparing.as_ref().is_some_and(|p| p.1 == uri);
        if !has {
            self.ready = None;
            let to_open = uri.clone();
            let n = self.job(move |c, n| {
                let r = open(c, &to_open, 0);
                In::Opened(n, to_open, r)
            });
            self.preparing = Some((n, uri));
        }
    }

    // ── Crossfade ──

    /// ¿Van seguidas en el disco que suena? Esas se graban para empalmar, no para mezclarse.
    fn same_album(&self, next: &Track) -> bool {
        let of = |t: &Track| t.album.as_ref().map(|a| a.uri.clone()).filter(|u| !u.is_empty());
        self.context.uri.contains(":album:") && !self.line.shuffle && self.line.current().and_then(of).is_some_and(|a| Some(a) == of(next))
    }

    /// Empieza el crossfade cuando toca. Entre dos de Spotify lo hace Soloist.
    fn blend(&mut self) {
        if self.bowing.take_if(|t| Instant::now() >= *t).is_some() {
            self.hush();
            self.sound.move_partner(0.0, 1.0, HUSH_MS, 30);
        }
        if self.leaving.as_mut().is_some_and(|l| !l.pour(self.volume)) {
            self.leaving = None;
        }
        if self.cross == 0 || !self.playing || self.through || self.line.repeat == "track" || self.leaving.is_some() || self.bowing.is_some() || self.veiled.is_some() {
            return;
        }
        let spotify = self.on_spotify();
        let (duration, at) = match &self.deck {
            _ if spotify => {
                let Some(p) = self.partner.as_ref().filter(|p| !p.waiting() && p.is_running()) else { return };
                (self.duration(), p.position())
            }
            Some(d) => (d.length_ms.unwrap_or(self.duration()), d.at()),
            None => return,
        };
        // En las muy cortas, como mucho un tercio.
        let len = self.cross.min(duration / 3);
        let left = duration.saturating_sub(at);
        let Some((_, next)) = self.line.peek() else { return };
        let to_spotify = from_spotify(&next.uri);
        let lead = if to_spotify { HIS_LAG_MS } else { 0 };
        if left > len + lead || left < TOO_SHORT_MS || self.same_album(next) {
            return;
        }
        let uri = next.uri.clone();
        match (spotify, to_spotify) {
            (true, true) => return,
            (_, false) if self.ready.as_ref().is_none_or(|r| r.0 != uri) => return,
            (false, true) if !self.partner.as_ref().is_some_and(|p| p.ready) => return,
            _ => {}
        }
        if spotify {
            // Termina un poco antes que la canción, para que no llegue a poner otra.
            let len = left.saturating_sub(2 * TAIL_MS);
            self.sound.move_partner(1.0, 0.0, 0, len);
            self.bowing = Some(Instant::now() + Duration::from_millis(len));
        } else if let Some(deck) = self.deck.take() {
            let gain = if self.even { deck.gain } else { 1.0 };
            self.leaving = Some(Leaving { deck, gain, output: self.output.take().map(|o| o.0), sound: self.sound.split(), fade: None, over: false });
        }
        self.line.next();
        self.fails = 0;
        self.resume = 0;
        if to_spotify {
            self.sound.move_partner(0.0, 0.0, 0, 1);
            self.veiled = Some(len.min(left));
            self.wanted = Some(0);
        } else {
            self.dim();
            self.deck = self.ready.take().map(|(_, d)| Deck { rise: len.min(left), ..d });
            self.sound.take_over(true);
        }
        self.arrive();
        if let Some(at) = self.wanted.take() {
            self.open_current(at);
        }
    }

    /// La que se va empieza a apagarse, para acabar justo con su final.
    fn dim(&mut self) {
        let cross = self.cross;
        if let Some(l) = &mut self.leaving {
            let at = l.deck.at();
            let left = l.deck.length_ms.map_or(cross, |d| d.saturating_sub(at));
            l.fade = Some((at, left.clamp(TOO_SHORT_MS, cross.max(TOO_SHORT_MS))));
        }
    }

    /// Deja de mezclar: se queda solo la canción actual.
    fn settle(&mut self) {
        self.leaving = None;
        let bowing = self.bowing.take().is_some();
        if bowing {
            self.hush();
        }
        if self.veiled.take().is_some() || bowing {
            self.sound.move_partner(0.0, 1.0, HUSH_MS, 30);
        }
    }

    /// Mantiene la salida con sonido por delante.
    fn feed(&mut self) {
        if self.looked.elapsed() > Duration::from_secs(1) {
            self.looked = Instant::now();
            // Cambió la salida de Windows (auriculares, altavoces…): se sigue en la nueva.
            if self.output.is_some() && wasapi::default_device() != self.device {
                self.output = None;
            }
        }
        if self.pour().is_err() {
            self.output = None;
            std::thread::sleep(Duration::from_millis(200));
        }
        self.show_level();
    }

    fn pour(&mut self) -> windows::core::Result<()> {
        loop {
            let pending = self.output.as_ref().map_or(Ok(0), |o| o.0.pending())?;
            let Some(d) = self.deck.as_mut().filter(|_| self.playing) else {
                // En pausa, la salida se suelta en cuanto termina lo escrito.
                if pending == 0 {
                    self.output = None;
                }
                return Ok(());
            };
            let rate = d.decoder.rate;
            if self.output.as_ref().is_some_and(|o| o.1 != rate) {
                if pending > 0 {
                    return Ok(());
                }
                self.output = None;
            }
            if self.output.is_none() {
                self.device = wasapi::default_device();
                self.output = Some((Output::at(rate)?, rate));
                self.sound.set_rate(rate);
                self.peaks.clear();
            }
            if pending as u64 * 1000 / rate as u64 >= FILL {
                return Ok(());
            }
            if !d.decoder.source.ready() {
                if !self.stalled && pending == 0 {
                    self.stalled = true;
                    self.say();
                }
                return Ok(());
            }
            self.buf.clear();
            match d.decoder.next(&mut self.buf) {
                Ok(true) => {}
                Ok(false) => {
                    self.advance();
                    // La siguiente entra ahora mismo, detrás de lo ya escrito.
                    if self.deck.is_some() {
                        continue;
                    }
                    return Ok(());
                }
                // Se cortó a medias, o caducó la dirección tras una pausa larga: se abre otra vez.
                Err(_) => {
                    let at = self.position();
                    self.fails += 1;
                    self.deck = None;
                    if self.fails >= MAX_FAILS {
                        self.resume = at;
                        self.stop("Se perdió la conexión con YouTube Music.");
                    } else {
                        self.wanted = Some(at);
                        self.stalled = true;
                        self.say();
                    }
                    return Ok(());
                }
            }
            let gain = if self.even { d.gain } else { 1.0 };
            if d.at() < d.rise {
                shape(&mut self.buf, d.at(), rate, |ms| rise(ms / d.rise as f32));
            }
            let peak = self.sound.process(&mut self.buf, level(self.volume, gain));
            if let Some((o, _)) = &self.output {
                o.write(&self.buf)?;
            }
            let before = d.at();
            d.written += self.buf.len() as u64;
            let after = d.at();
            if before < HEARD_MS && after >= HEARD_MS {
                self.fails = 0;
                report(&self.catalog, d.report.take());
            }
            self.total += self.buf.len() as u64;
            self.peaks.push_back((self.total, peak));
            if self.stalled {
                self.stalled = false;
                self.say();
            }
        }
    }

    /// El vúmetro va con lo que se oye, no con lo que se escribe.
    fn show_level(&mut self) {
        let Some(pending) = self.output.as_ref().and_then(|o| o.0.pending().ok()) else {
            self.peaks.clear();
            return self.sound.show([0.0; 2]);
        };
        let heard = self.total.saturating_sub(pending as u64);
        while self.peaks.len() > 1 && self.peaks[0].0 < heard {
            self.peaks.pop_front();
        }
        self.sound.show(self.peaks.front().filter(|_| pending > 0).map_or([0.0; 2], |p| p.1));
    }
}

impl Leaving {
    /// Escribe lo que falte. `false` cuando ya no se oye.
    fn pour(&mut self, volume: u8) -> bool {
        let Some(output) = &self.output else { return false };
        let rate = self.deck.decoder.rate;
        let mut buf = Vec::new();
        loop {
            let Ok(pending) = output.pending() else { return false };
            if self.over {
                return pending > 0;
            }
            if pending as u64 * 1000 / rate as u64 >= FILL || !self.deck.decoder.source.ready() {
                return true;
            }
            buf.clear();
            let at = self.deck.at();
            // Si se corta a medias, se acaba antes: la otra ya está sonando.
            self.over = !matches!(self.deck.decoder.next(&mut buf), Ok(true)) || self.fade.is_some_and(|(from, len)| at >= from + len);
            if self.over {
                continue;
            }
            if let Some((from, len)) = self.fade {
                shape(&mut buf, at - from, rate, |ms| fall(ms / len as f32));
            }
            self.sound.process(&mut buf, level(volume, self.gain));
            if output.write(&buf).is_err() {
                return false;
            }
            self.deck.written += buf.len() as u64;
        }
    }
}

/// Aplica una curva de volumen a un trozo que empieza en `from` ms.
fn shape(buf: &mut [Frame], from: u64, rate: u32, curve: impl Fn(f32) -> f32) {
    for (i, f) in buf.iter_mut().enumerate() {
        let g = curve(from as f32 + i as f32 * 1000.0 / rate as f32);
        *f = [f[0] * g, f[1] * g];
    }
}

/// La misma curva que Soloist, medida: medio decibelio por punto, y del 10 para abajo se va
/// apagando. Con otra, al cambiar de servicio saltaría el volumen sin tocar la barra.
fn loudness(volume: u8) -> f32 {
    let v = volume.min(100) as f32;
    10f32.powf((v - 100.0) / 40.0) * (v / 10.0).min(1.0).sqrt()
}

/// Lo que se multiplica el sonido. Nunca más de 1: distorsionaría.
fn level(volume: u8, gain: f32) -> f32 {
    (loudness(volume) * gain).min(1.0)
}

/// En las pruebas no se toca el historial de nadie.
fn report(catalog: &Arc<Catalog>, url: Option<String>) {
    if cfg!(any(test, feature = "pruebas")) {
        return;
    }
    if let Some(url) = url {
        let c = catalog.clone();
        std::thread::spawn(move || c.client()?.report(&url));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(names: &str) -> Vec<Track> {
        names.chars().map(|c| Track { uri: format!("youtube:track:{c}"), name: c.to_string(), ..Default::default() }).collect()
    }

    fn name(l: &Line) -> &str {
        l.current().map_or("-", |t| t.name.as_str())
    }

    /// La cola común con un Soloist de mentira.
    struct Mixed {
        p: Player,
        orders: Receiver<Do>,
        said: Receiver<Event>,
        _audio: crate::audio::Audio,
        _inbox: Receiver<In>,
    }

    fn mix(list: &str) -> Vec<Track> {
        // Mayúsculas de Spotify, minúsculas de YouTube Music.
        let of = |c: char| if c.is_uppercase() { format!("spotify:track:{c}") } else { format!("youtube:track:{c}") };
        list.chars().map(|c| Track { uri: of(c), name: c.to_string(), duration_ms: 200_000, ..Default::default() }).collect()
    }

    impl Mixed {
        fn new() -> Self {
            let session = crate::youtube::session::Session::new(Vec::new(), String::new());
            let catalog = Arc::new(Catalog::new(session));
            let api = Api::both(&Api::new(String::new(), Default::default()), catalog.clone(), Service::Spotify);
            let audio = crate::audio::Audio::new();
            let (me, inbox) = channel();
            let (tell, said) = channel();
            let p = Player::new(api, catalog, me, audio.direct(), 50, false, Box::new(move |e| drop(tell.send(e))));
            let (to, orders) = channel();
            let mut m = Self { p, orders, said, _audio: audio, _inbox: inbox };
            m.p.handle(In::Link(1, Some(to)));
            m.hear(Event::Auth { logged_in: true, is_active: true });
            m
        }
        fn hear(&mut self, e: Event) {
            self.p.handle(In::Spotify(1, e));
            self.turn();
        }
        /// Una vuelta del motor.
        fn turn(&mut self) {
            if let Some(at) = self.p.wanted.take() {
                self.p.open_current(at);
            }
            self.p.watch();
            self.p.prepare();
            self.p.auth();
        }
        fn play(&mut self, list: &str) {
            let tracks = mix(list);
            let uris = tracks.iter().map(|t| t.uri.clone()).collect();
            self.p.handle(In::Load(Request { uris, tracks, whole: true, ..Default::default() }));
            self.turn();
        }
        /// Soloist está poniendo `c` por `ms`.
        fn plays(&mut self, c: char, ms: u64) {
            self.hear(Event::Track(Entity { uri: format!("spotify:track:{c}"), name: c.to_string(), ..Default::default() }));
            self.hear(Event::Position { position_ms: ms, advancing: true });
        }
        fn sent(&self) -> Vec<String> {
            self.orders.try_iter().map(|c| format!("{c:?}").replace("spotify:track:", "")).collect()
        }
        fn now(&self) -> &str {
            name(&self.p.line)
        }
    }

    #[test]
    fn mixed_queue_follows_spotify_without_gaps() {
        let mut m = Mixed::new();
        m.play("ABc");
        assert_eq!(m.sent(), ["Volume(50)", "Play(Some(\"A\"))"]);
        m.plays('A', 0);
        assert!(m.sent().is_empty(), "nada que hacer hasta el final");
        m.hear(Event::Position { position_ms: 180_000, advancing: true });
        assert_eq!(m.sent(), ["AddToQueue(\"B\")"], "la siguiente va a su cola, una vez");
        m.hear(Event::Position { position_ms: 190_000, advancing: true });
        assert!(m.sent().is_empty());
        // Cambia él solo: la cola lo sigue sin cortar.
        m.plays('B', 10);
        assert_eq!((m.now(), m.sent().len()), ("B", 0));
    }

    #[test]
    fn mixed_queue_hands_over_to_youtube() {
        let mut m = Mixed::new();
        m.play("Ab");
        m.plays('A', 180_000);
        assert!(m.p.preparing.is_some(), "abre la de YouTube con tiempo");
        m.sent();
        m.hear(Event::Position { position_ms: 199_950, advancing: true });
        assert_eq!((m.now(), m.sent()), ("b", vec!["Pause".to_string()]), "lo calla antes de que ponga otra");
        // Aún asoma la canción que iba a poner él.
        m.plays('Z', 0);
        assert_eq!((m.now(), m.p.through, m.sent()), ("b", false, vec!["Pause".to_string()]));
        // Y de vuelta a Spotify.
        m.p.handle(In::Do(Do::Prev));
        m.turn();
        assert_eq!((m.now(), m.sent().last().cloned()), ("A", Some("Play(Some(\"A\"))".to_string())));
    }

    #[test]
    fn mixed_queue_corrects_and_steps_aside() {
        let mut m = Mixed::new();
        m.play("AB");
        m.plays('A', 199_000);
        m.sent();
        // Se acabó y él puso otra: se corrige.
        m.plays('Z', 0);
        assert_eq!((m.now(), m.sent().last().cloned()), ("B", Some("Play(Some(\"B\"))".to_string())));
        m.plays('B', 50_000);
        // A media canción, en cambio, es que la eligieron en el teléfono.
        m.plays('Q', 0);
        assert!(m.p.through);
        m.p.handle(In::Do(Do::Next));
        assert_eq!(m.sent().last().map(String::as_str), Some("Next"), "manda Soloist");
        // Al elegir algo en la app, vuelve a mandar la cola común.
        m.play("c");
        assert_eq!((m.now(), m.p.through), ("c", false));
    }

    #[test]
    fn mixed_queue_adds_from_either() {
        let mut m = Mixed::new();
        m.plays('Q', 5_000);
        assert!(m.p.through);
        m.p.known = mix("x").into_iter().map(|t| (t.uri.clone(), t)).collect();
        m.p.handle(In::Do(Do::AddToQueue("youtube:track:x".into())));
        m.turn();
        assert_eq!((m.now(), m.p.through, m.p.line.queue.len()), ("Q", false, 1), "sigue lo que sonaba y luego la añadida");
        assert!(m.sent().iter().all(|c| !c.starts_with("Play") && c != "Pause"), "sin cortes");
        assert!(m.p.position() >= 5_000);
    }

    #[test]
    fn mixed_queue_pauses_and_goes_away() {
        let mut m = Mixed::new();
        m.play("Ab");
        m.plays('A', 30_000);
        m.sent();
        m.p.handle(In::Do(Do::Pause));
        assert_eq!(m.sent(), ["Pause"]);
        m.p.handle(In::Do(Do::Play(None)));
        m.turn();
        assert_eq!(m.sent(), ["Play(None)"], "sigue donde estaba");
        m.said.try_iter().for_each(drop);
        m.hear(Event::Auth { logged_in: true, is_active: false });
        assert!(m.said.try_iter().any(|e| matches!(e, Event::Auth { is_active: false, .. })), "la app deja de mandar aquí");
        // Volver a traerla.
        m.p.handle(In::Do(Do::Play(None)));
        m.turn();
        assert!(m.sent().contains(&"Activate".to_string()));
    }

    /// Una canción de verdad (8 s de tonos) por la que ya va en `at` ms.
    fn deck(at: u64) -> Deck {
        let data = include_bytes!("../../assets/youtube/pruebas/tono.m4a").to_vec();
        let size = data.len() as u64;
        let decoder = Decoder::open(Remote::open(crate::youtube::source::tests::serve(data), size, ureq::Agent::new())).unwrap();
        Deck { decoder, gain: 1.0, length_ms: Some(8_023), report: None, from_ms: at, written: 0, rise: 0 }
    }

    #[test]
    fn crossfades_two_from_youtube() {
        let mut m = Mixed::new();
        m.p.handle(In::Cross(2));
        m.play("ab");
        m.p.deck = Some(deck(5_000));
        m.p.ready = Some(("youtube:track:b".into(), deck(0)));
        m.p.blend();
        assert_eq!((m.now(), m.p.leaving.is_some()), ("a", false), "aún no toca");
        m.p.deck.as_mut().unwrap().from_ms = 6_100;
        m.p.blend();
        assert_eq!(m.now(), "b");
        let (from, len) = m.p.leaving.as_ref().unwrap().fade.unwrap();
        assert!(from == 6_100 && (1_700..=2_000).contains(&len), "se apaga justo hasta su final: {len}");
        assert!(m.p.deck.as_ref().unwrap().rise.abs_diff(len) < 50);
        // Saltar durante la mezcla la corta.
        m.p.handle(In::Do(Do::Pause));
        assert!(m.p.leaving.is_none() && !m.p.playing);
    }

    /// Con la salida de sonido de este PC: suenan dos tonos, bajito, y no puede haber ni un corte.
    #[test]
    #[ignore = "suena por los altavoces"]
    fn crossfades_out_loud() {
        crate::wasapi::init();
        let mut m = Mixed::new();
        m.p.volume = 60;
        m.p.handle(In::Cross(2));
        m.play("ab");
        m.p.deck = Some(deck(0));
        m.p.deck.as_mut().unwrap().decoder.seek(4_000).unwrap();
        m.p.deck.as_mut().unwrap().from_ms = 4_000;
        m.p.ready = Some(("youtube:track:b".into(), deck(0)));
        m.p.sound.take_over(true);
        let (t, mut both, mut lowest, mut lines) = (Instant::now(), None, f32::MAX, Vec::new());
        let mut ended = None;
        while t.elapsed() < Duration::from_secs(6) {
            m.p.blend();
            m.p.feed();
            if lines.is_empty() {
                lines = crate::wasapi::Session::of(std::process::id());
            }
            if m.p.leaving.is_some() {
                both.get_or_insert(t.elapsed());
            } else if both.is_some() {
                ended.get_or_insert(t.elapsed());
            }
            if t.elapsed() > Duration::from_millis(700) {
                lowest = lowest.min(lines.iter().map(|l| l.peaks()[0]).fold(0.0, f32::max));
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        println!("mezcla de {both:?} a {ended:?}; mínimo {lowest}; va por {}", m.p.position());
        assert_eq!(m.now(), "b");
        assert!((ended.unwrap() - both.unwrap()).as_millis().abs_diff(2_000) < 400);
        assert!(lowest > 0.002, "hubo un silencio");

        // Y la línea de otro programa (aquí, la de este) baja poco a poco y recupera su volumen.
        lines[0].set_volume(0.8);
        m._audio.attach(std::process::id());
        std::thread::sleep(Duration::from_millis(200));
        m.p.sound.move_partner(1.0, 0.0, 0, 600);
        let mut seen = Vec::new();
        for _ in 0..9 {
            std::thread::sleep(Duration::from_millis(100));
            m.p.feed();
            seen.push(lines[0].volume());
        }
        m.p.sound.move_partner(0.0, 1.0, 0, 300);
        std::thread::sleep(Duration::from_millis(500));
        println!("{seen:?} y al volver {}", lines[0].volume());
        assert!(seen.windows(2).all(|w| w[1] <= w[0]) && seen[8] == 0.0 && (lines[0].volume() - 0.8).abs() < 0.01);
        lines[0].set_volume(1.0);
    }

    #[test]
    fn crossfades_between_services() {
        let mut m = Mixed::new();
        m.p.handle(In::Cross(5));
        m.play("Ab");
        m.plays('A', 180_000);
        m.p.ready = Some(("youtube:track:b".into(), deck(0)));
        m.sent();
        m.p.blend();
        assert_eq!(m.now(), "A");
        m.hear(Event::Position { position_ms: 195_100, advancing: true });
        m.p.blend();
        assert_eq!((m.now(), m.sent().len()), ("b", 0), "suenan las dos");
        // Lo que cuente mientras se despide no cambia nada.
        m.hear(Event::Position { position_ms: 197_000, advancing: true });
        assert_eq!((m.now(), m.p.through), ("b", false));
        m.p.bowing = Some(Instant::now());
        m.p.blend();
        assert_eq!(m.sent(), ["Pause"], "y al final se calla");

        // Al revés: la de Spotify se pide con ventaja y entra cuando empieza de verdad.
        let mut m = Mixed::new();
        m.p.handle(In::Cross(2));
        m.play("aB");
        m.sent();
        m.p.deck = Some(deck(5_300));
        m.p.blend();
        assert_eq!((m.now(), m.sent().last().cloned()), ("B", Some("Play(Some(\"B\"))".to_string())));
        assert!(m.p.veiled.is_some() && m.p.leaving.as_ref().unwrap().fade.is_none(), "la otra no baja hasta entonces");
        m.p.leaving.as_mut().unwrap().deck.from_ms = 6_000;
        m.plays('B', 0);
        assert!(m.p.veiled.is_none());
    }

    #[test]
    fn some_changes_do_not_crossfade() {
        let mut m = Mixed::new();
        m.p.handle(In::Cross(5));
        // Dos de Spotify: lo hace Soloist, que se adelanta.
        m.play("AB");
        m.plays('A', 197_000);
        m.p.blend();
        assert_eq!((m.now(), m.p.bowing.is_some()), ("A", false));
        // Repetir una canción, y seguidas de un mismo disco.
        m.play("ab");
        m.p.deck = Some(deck(6_000));
        m.p.ready = Some(("youtube:track:b".into(), deck(0)));
        m.p.line.repeat = "track".into();
        m.p.blend();
        assert_eq!(m.now(), "a");
        m.p.line.repeat = "off".into();
        m.p.context.uri = "youtube:album:x".into();
        for t in &mut m.p.line.tracks {
            t.album = Some(AlbumRef { uri: "youtube:album:x".into(), ..Default::default() });
        }
        m.p.blend();
        assert_eq!(m.now(), "a");
    }

    #[test]
    fn the_volume_bar_matches_soloist() {
        // Lo medido en Soloist 1.3.10 con la misma canción, respecto al 100 %.
        for (v, db) in [(100, 0.0), (80, -10.0), (40, -30.0), (30, -34.9), (20, -40.0), (10, -45.0), (5, -50.9)] {
            assert!((20.0 * loudness(v).log10() - db).abs() < 0.6, "{v}");
        }
        assert_eq!((loudness(0), level(100, 2.0)), (0.0, 1.0));
    }

    #[test]
    fn the_curves_keep_the_power() {
        for i in 0..=10 {
            let x = i as f32 / 10.0;
            assert!((rise(x).powi(2) + fall(x).powi(2) - 1.0).abs() < 1e-4);
        }
        let mut b = vec![[1.0; 2]; 1000];
        shape(&mut b, 0, 1000, |ms| rise(ms / 1000.0));
        assert!(b[0][0] == 0.0 && b[999][1] > 0.99 && b.windows(2).all(|w| w[1][0] >= w[0][0]));
    }

    #[test]
    fn follows_the_list_and_the_queue() {
        let mut l = Line::new();
        l.set(songs("abc"), Some("youtube:track:b"));
        l.queue.extend(songs("x"));
        assert_eq!(name(&l), "b");
        assert!(l.next());
        assert_eq!(name(&l), "x", "lo añadido va primero");
        assert!(l.next());
        assert_eq!(name(&l), "c");
        assert!(!l.next(), "se acabó");
        l.append(songs("cd"));
        assert!(l.next());
        assert_eq!((name(&l), l.tracks.len()), ("d", 4), "sin repetir");
        l.repeat = "context".into();
        assert!(l.next());
        assert_eq!(name(&l), "a");
        l.prev();
        assert_eq!(name(&l), "a", "no hay nada antes");
    }

    #[test]
    fn returns_from_an_added_song() {
        let mut l = Line::new();
        l.set(songs("ab"), None);
        l.queue.extend(songs("x"));
        l.next();
        l.prev();
        assert_eq!(name(&l), "a");
    }

    #[test]
    fn shuffles_keeping_the_current() {
        let mut l = Line::new();
        l.set(songs("abcdefghij"), Some("youtube:track:e"));
        l.set_shuffle(true);
        assert_eq!((name(&l), l.at), ("e", 0));
        let mut seen: Vec<String> = vec![name(&l).into()];
        while l.next() {
            seen.push(name(&l).into());
        }
        seen.sort();
        assert_eq!(seen.concat(), "abcdefghij", "todas, una vez");
        let now = name(&l).to_owned();
        l.set_shuffle(false);
        assert_eq!(name(&l), now);
        assert_eq!(l.order, (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn tells_what_comes_next() {
        let mut l = Line::new();
        l.set(songs("abc"), Some("youtube:track:b"));
        l.queue.extend(songs("x"));
        let Event::Queue { previous, upcoming } = l.event() else { panic!() };
        let names = |e: &[Entity]| e.iter().map(|e| e.name.as_str()).collect::<String>();
        assert_eq!((names(&previous), names(&upcoming)), ("a".into(), "xc".into()));
        l.queue.clear();
        l.set(Vec::new(), None);
        assert!(matches!(l.event(), Event::Queue { previous, upcoming } if previous.is_empty() && upcoming.is_empty()));
    }
}
