//! Estado de la aplicación y lógica (sin dibujo; el dibujo está en `views.rs`).
//!
//! Modelo de hilos:
//! - El hilo principal dibuja la interfaz con egui (solo repinta cuando algo cambia).
//! - Cada petición a la Web API se ejecuta en un hilo corto (`spawn`) que manda `Msg` por
//!   un canal; la interfaz los procesa al principio de cada frame.
//! - Soloist tiene su propio hilo WebSocket que envía `SoloistEvent` por otro canal.

use crate::api::{self, AlbumRef, Api, Artist, Device, Playlist, SearchResults, Show, Track, User};
use crate::auth;
use crate::config::{move_to_folder, Config, Folder, Tokens};
use crate::dj::{self, Block};
use crate::media::{Media, MediaKey};
use crate::taskbar::Taskbar;
use crate::picture::{self, Picture};
use crate::release::Release;
use crate::audio::Audio;
use crate::soloist::{self, Entity, Soloist, SoloistCommand, SoloistEvent};
use crate::setup::Setup;
use crate::stats::{self, Span, Stats};
use crate::updater;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ───────────────────────────── Tipos ─────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Home,
    Search,
    Dj,
    Liked,
    Top,
    Episodes,
    Library,
    Playlist(String),
    Album(String),
    Artist(String),
    Show(String),
    Profile,
    Stats,
    Settings,
}

impl View {
    /// Pantalla que corresponde a una URI de Spotify ("spotify:album:…").
    pub fn from_uri(uri: &str) -> Option<Self> {
        let mut p = uri.split(':').skip(1);
        let (kind, id) = (p.next()?, p.next()?.to_owned());
        Some(match kind {
            "album" => Self::Album(id),
            "artist" => Self::Artist(id),
            "playlist" => Self::Playlist(id),
            "show" => Self::Show(id),
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ListKind {
    #[default]
    Other,
    Playlist {
        id: String,
        editable: bool,
        owned: bool,
        public: bool,
        description: String,
    },
    Album,
    Show,
}

/// Una lista de canciones lista para mostrar (playlist, álbum, favoritos…).
#[derive(Clone, Debug, Default)]
pub struct TrackList {
    pub kind: ListKind,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub image: Option<String>,
    /// URI del contexto (álbum/playlist/podcast) para reproducir "en contexto".
    pub context_uri: Option<String>,
    pub tracks: Vec<Track>,
    pub total: Option<u32>,
    /// Aviso a mostrar (p. ej. playlist ajena sin canciones visibles).
    pub note: Option<String>,
    pub show_album: bool,
}

#[derive(Clone, Debug)]
pub enum Content {
    None,
    Tracks(TrackList),
    Artist { artist: Artist, popular: Vec<Track>, albums: Vec<AlbumRef> },
    Home { recent: Vec<Track>, top_tracks: Vec<Track>, top_artists: Vec<Artist> },
    Profile { top_tracks: Vec<Track>, top_artists: Vec<Artist> },
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    Default,
    Title,
    Artist,
    Album,
    Duration,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LibFilter {
    All,
    Playlists,
    Albums,
    Artists,
    Shows,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SearchTab {
    All,
    Tracks,
    Artists,
    Albums,
    Playlists,
    Shows,
    Episodes,
}

impl SearchTab {
    fn types(self) -> &'static str {
        match self {
            Self::All => "track,album,artist,playlist,show,episode",
            Self::Tracks => "track",
            Self::Artists => "artist",
            Self::Albums => "album",
            Self::Playlists => "playlist",
            Self::Shows => "show",
            Self::Episodes => "episode",
        }
    }
}

/// Elemento de "Tu biblioteca".
#[derive(Clone, Debug)]
pub struct LibItem {
    pub filter: LibFilter,
    pub title: String,
    pub subtitle: String,
    pub image: Option<String>,
    pub uri: String,
    /// Playlist propia: se le pueden añadir canciones.
    pub editable_id: Option<String>,
    /// En las playlists creadas por ti, si se ven en tu perfil.
    pub own: Option<bool>,
}

#[derive(Default)]
pub struct Library {
    pub playlists: Vec<Playlist>,
    pub albums: Vec<AlbumRef>,
    pub artists: Vec<Artist>,
    pub shows: Vec<Show>,
}

/// Formulario de crear o editar una playlist.
#[derive(Default)]
pub struct PlaylistForm {
    pub id: Option<String>,
    pub name: String,
    pub description: String,
    pub public: bool,
    /// Canciones que se añaden al crearla.
    pub add: Vec<String>,
    /// Portada que ya tiene.
    pub image: Option<String>,
    /// Portada nueva: el JPG y su vista previa.
    pub picture: Option<(Vec<u8>, egui::TextureHandle)>,
}

/// Mezcla del DJ.
#[derive(Default)]
pub struct Dj {
    pub blocks: Vec<Block>,
    pub loading: bool,
    pub error: Option<String>,
    /// Lo que suena salió del DJ.
    pub on: bool,
    /// Empezar a sonar en cuanto la mezcla esté lista.
    autoplay: bool,
    /// Canción por la que va (índice contando todos los bloques).
    pub at: Option<usize>,
    /// Cuántas canciones tiene ya el reproductor.
    sent: usize,
}

impl Dj {
    pub fn tracks(&self) -> impl Iterator<Item = &Track> {
        self.blocks.iter().flat_map(|b| &b.tracks)
    }
    /// (bloque, primera canción del bloque siguiente)
    pub fn block_of(&self, track: usize) -> Option<(usize, usize)> {
        let mut end = 0;
        self.blocks.iter().enumerate().find_map(|(i, b)| {
            end += b.tracks.len();
            (track < end).then_some((i, end))
        })
    }
    /// Dónde está `uri`, mirando primero de la posición actual en adelante.
    fn find(&self, uri: &str) -> Option<usize> {
        let from = self.at.unwrap_or(0);
        self.tracks().skip(from).position(|t| t.uri == uri).map(|i| i + from).or_else(|| self.tracks().position(|t| t.uri == uri))
    }
}

/// Ventanas emergentes con formulario.
pub enum Dialog {
    Playlist(PlaylistForm),
    DeletePlaylist { uri: String, name: String },
    /// Crear (`at` vacío) o renombrar una carpeta; `add`, la playlist que se mete al crearla.
    Folder { at: Option<usize>, name: String, add: Option<String> },
    ClearStats,
    /// Lo nuevo, después de actualizar.
    News(Vec<&'static crate::news::New>),
}

/// Actualización de la propia app.
pub enum Update {
    None,
    Available(Release),
    /// Avance de 0 a 1000.
    Downloading(Release, Arc<AtomicU32>),
    Failed(Release, String),
}

/// Mensajes de los hilos de trabajo hacia la interfaz.
pub enum Msg {
    LoggedIn(Arc<Api>, User),
    LoginFailed(String),
    /// Falló la comprobación inicial (sin red, por ejemplo): se reintenta.
    ProfileFailed(String),
    Library(Library),
    LibraryFailed(String),
    Content(u64, Content),
    /// Más canciones para la lista que se está viendo.
    Append(u64, Vec<Track>),
    Loaded(u64),
    LoadFailed(u64, String),
    Search { seq: u64, results: SearchResults, append: bool },
    Playback(Option<api::PlaybackState>),
    PlaybackFailed(String),
    Saved(Vec<(String, bool)>),
    SavedFailed(Vec<String>),
    /// La Web API no pudo iniciar la reproducción: probar con Soloist directamente.
    PlayFallback(String, String),
    Devices(Vec<Device>),
    Queue(Vec<Track>),
    /// La playlist y, si la imagen falló, por qué.
    PlaylistCreated(Playlist, Option<String>),
    LibraryChanged(String),
    /// Cambió la playlist abierta en el servidor.
    ContentChanged(String),
    /// Bloques nuevos del DJ.
    Dj(Result<Vec<Block>, String>),
    /// Imagen elegida para una playlist (`None` si se canceló).
    Picture(Option<Result<Picture, String>>),
    SoloistDownloaded(Result<PathBuf, String>),
    /// Resultado de buscar versiones; `true` si lo pidió el usuario.
    Release(Result<Option<Release>, String>, bool),
    InstallerReady(Result<PathBuf, String>),
    Error(String),
    Info(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Repeat {
    Off,
    Context,
    Track,
}

impl Repeat {
    pub fn from_str(s: &str) -> Self {
        match s {
            "context" => Self::Context,
            "track" => Self::Track,
            _ => Self::Off,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Context => "context",
            Self::Track => "track",
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Context,
            Self::Context => Self::Track,
            Self::Track => Self::Off,
        }
    }
}

/// Lo que está sonando, venga de Soloist o de la Web API.
#[derive(Clone, Debug)]
pub struct NowPlaying {
    pub uri: String,
    pub title: String,
    pub artists: String,
    /// (nombre, uri) de cada artista, para enlazarlos.
    pub artist_links: Vec<(String, String)>,
    pub album: String,
    pub album_uri: String,
    pub context_uri: String,
    pub context_name: String,
    pub cover: Option<String>,
    pub cover_large: Option<String>,
    pub duration_ms: u64,
    position_ms: u64,
    anchor: Instant,
    pub playing: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub volume: u8,
    pub device: String,
    pub quality: String,
}

impl Default for NowPlaying {
    fn default() -> Self {
        Self {
            uri: String::new(),
            title: String::new(),
            artists: String::new(),
            artist_links: Vec::new(),
            album: String::new(),
            album_uri: String::new(),
            context_uri: String::new(),
            context_name: String::new(),
            cover: None,
            cover_large: None,
            duration_ms: 0,
            position_ms: 0,
            anchor: Instant::now(),
            playing: false,
            shuffle: false,
            repeat: Repeat::Off,
            volume: 50,
            device: String::new(),
            quality: String::new(),
        }
    }
}

impl NowPlaying {
    /// Posición interpolada localmente (para que la barra avance sin pedir nada a la red).
    pub fn position(&self) -> u64 {
        let p = if self.playing {
            self.position_ms + self.anchor.elapsed().as_millis() as u64
        } else {
            self.position_ms
        };
        if self.duration_ms > 0 { p.min(self.duration_ms) } else { p }
    }
    pub fn set_position(&mut self, ms: u64) {
        self.position_ms = ms;
        self.anchor = Instant::now();
    }
    fn set_playing(&mut self, playing: bool) {
        let pos = self.position();
        self.playing = playing;
        self.set_position(pos);
    }
}

#[derive(Default)]
pub struct SoloistStatus {
    pub connected: bool,
    pub logged_in: bool,
    pub is_active: bool,
    pub message: String,
    pub days_left: Option<u32>,
}

#[derive(Clone)]
pub enum Ctl {
    TogglePlay,
    Next,
    Prev,
    Seek(u64),
    Volume(u8),
    Shuffle(bool),
    Repeat(Repeat),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Sleep {
    At(Instant),
    EndOfTrack,
}

/// Volumen por mandar a otro dispositivo. Va de uno en uno: así nunca llega uno viejo
/// después del último, y no se satura a Spotify al arrastrar.
#[derive(Default)]
struct VolumeOut {
    next: Option<u8>,
    busy: bool,
}

/// Qué reproducir. Si el contexto falla se prueba con `uris`.
#[derive(Default)]
pub struct PlayReq {
    pub context_uri: Option<String>,
    pub uris: Vec<String>,
    pub offset: Option<String>,
    pub position_ms: u64,
    /// `Some(true)` = empezar en aleatorio.
    pub shuffle: Option<bool>,
    /// Es la mezcla del DJ.
    pub dj: bool,
}

// ───────────────────────────── App ─────────────────────────────

/// Reproducir listas sueltas: la Web API acepta un máximo práctico de URIs por petición.
const MAX_URIS: usize = 100;

pub struct MicroMusicApp {
    /// Guía de la primera vez, mientras esté abierta.
    pub(crate) setup: Option<Setup>,
    pub(crate) ctx: egui::Context,
    pub(crate) config: Config,
    pub(crate) draft: Config,
    pub(crate) api: Option<Arc<Api>>,
    pub(crate) user: Option<User>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    sol_rx: Option<Receiver<SoloistEvent>>,
    /// Antes que `soloist`: al cerrar debe devolverle su volumen mientras aún existe.
    pub(crate) audio: Audio,
    pub(crate) soloist: Option<Soloist>,
    pub(crate) sol: SoloistStatus,
    /// Id de Soloist en Spotify Connect, recordado para no preguntarlo en cada canción.
    sol_device: Arc<Mutex<Option<String>>>,
    pub(crate) updating: bool,
    pub(crate) update: Update,
    /// Se muestra el aviso de versión nueva.
    pub(crate) show_update: bool,
    pub(crate) checking: bool,
    last_check: Option<Instant>,
    update_failed_at: Option<Instant>,
    media: Option<Media>,
    taskbar: Option<Taskbar>,

    pub(crate) view: View,
    history: Vec<View>,
    forward: Vec<View>,
    /// Número de la carga actual; los hilos de cargas anteriores paran al ver que cambió.
    seq: Arc<AtomicU64>,
    pub(crate) loading: bool,
    loading_since: Instant,
    pub(crate) content: Content,
    home_cache: Option<(Instant, Content)>,
    pub(crate) library: Vec<LibItem>,
    pub(crate) library_loaded: bool,
    /// La biblioteca no llegó tras insistir.
    pub(crate) library_error: Option<String>,
    /// Apartado abierto en Ajustes.
    pub(crate) tab: crate::settings::Tab,
    /// Nombre del preset que se está escribiendo.
    pub(crate) eq_name: String,
    pub(crate) lib_filter: LibFilter,
    pub(crate) lib_query: String,
    pub(crate) top_range: &'static str,
    pub(crate) stats: Stats,
    pub(crate) stats_span: Span,

    pub(crate) filter: String,
    pub(crate) sort: Sort,
    pub(crate) sort_desc: bool,
    visible: Vec<usize>,
    visible_key: (u64, usize, String, Sort, bool),

    pub(crate) search_query: String,
    pub(crate) search_tab: SearchTab,
    pub(crate) search: Option<SearchResults>,
    pub(crate) search_more: bool,
    search_done: (String, SearchTab),
    pub(crate) search_error: Option<String>,
    search_typed: Option<Instant>,
    pub(crate) focus_search: bool,

    pub(crate) login_pending: bool,
    pub(crate) session_expired: bool,
    last_profile: Instant,
    profile_pending: bool,

    pub(crate) now: NowPlaying,
    pub(crate) queue: Vec<Entity>,
    pub(crate) previous: Vec<Entity>,
    pub(crate) show_queue: bool,
    pub(crate) show_now: bool,
    pub(crate) mini: bool,
    pub(crate) mini_prev_size: egui::Vec2,
    pub(crate) devices: Option<Vec<Device>>,
    pub(crate) sleep: Option<Sleep>,
    volume_before_mute: u8,
    /// ¿Está en la biblioteca? (canciones, álbumes, artistas, playlists…)
    pub(crate) saved: HashMap<String, bool>,
    /// URIs visibles cuyo estado aún no conocemos.
    pub(crate) want_saved: std::cell::RefCell<HashSet<String>>,
    asked_saved: HashSet<String>,
    last_saved_ask: Instant,
    pub(crate) seek_drag: Option<f32>,
    pub(crate) volume_drag: Option<f32>,
    /// Último volumen mandado sin soltar la barra, y cuándo.
    volume_live: (u8, Instant),
    volume_out: Arc<Mutex<VolumeOut>>,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) picking: bool,
    pub(crate) dj: Dj,

    last_poll: Instant,
    poll_pending: bool,
    pub(crate) toast: Option<(String, bool, Instant)>,
}

fn ago(secs: u64) -> Instant {
    Instant::now().checked_sub(Duration::from_secs(secs)).unwrap_or_else(Instant::now)
}

fn track_entity(t: &Track) -> Entity {
    Entity {
        uri: t.uri.clone(),
        name: t.name.clone(),
        artists: api::artist_names(&t.artists),
        cover: t.cover(64),
        duration_ms: t.duration_ms,
        ..Default::default()
    }
}

impl MicroMusicApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut config = Config::load();
        // Quien ya lo tenía configurado de antes no necesita la guía.
        if !config.setup_done && config.setup_step == 0 && !config.client_id.is_empty() && !config.soloist_api_key.is_empty() {
            config.setup_done = true;
            config.save();
        }
        crate::views::apply_theme(&cc.egui_ctx, &config.palette);
        let (tx, rx) = channel();
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            setup: (!config.setup_done).then(|| Setup::at(config.setup_step)),
            draft: config.clone(),
            config,
            api: None,
            user: None,
            tx,
            rx,
            sol_rx: None,
            audio: Audio::new(),
            soloist: None,
            sol: SoloistStatus::default(),
            sol_device: Arc::default(),
            updating: false,
            update: Update::None,
            show_update: false,
            checking: false,
            last_check: None,
            update_failed_at: None,
            media: Media::new(cc),
            taskbar: {
                crate::frame::install(cc);
                Taskbar::new(cc)
            },
            view: View::Home,
            history: Vec::new(),
            forward: Vec::new(),
            seq: Arc::default(),
            loading: false,
            loading_since: Instant::now(),
            content: Content::None,
            home_cache: None,
            library: Vec::new(),
            library_loaded: false,
            library_error: None,
            tab: Default::default(),
            eq_name: String::new(),
            lib_filter: LibFilter::All,
            lib_query: String::new(),
            top_range: "short_term",
            stats: Stats::load(),
            stats_span: Span::Week,
            filter: String::new(),
            sort: Sort::Default,
            sort_desc: false,
            visible: Vec::new(),
            visible_key: (u64::MAX, 0, String::new(), Sort::Default, false),
            search_query: String::new(),
            search_tab: SearchTab::All,
            search: None,
            search_more: false,
            search_done: (String::new(), SearchTab::All),
            search_error: None,
            search_typed: None,
            focus_search: false,
            login_pending: false,
            session_expired: false,
            last_profile: Instant::now(),
            profile_pending: false,
            now: NowPlaying::default(),
            queue: Vec::new(),
            previous: Vec::new(),
            show_queue: false,
            show_now: false,
            mini: false,
            mini_prev_size: egui::vec2(1180.0, 760.0),
            devices: None,
            sleep: None,
            volume_before_mute: 50,
            saved: HashMap::new(),
            want_saved: Default::default(),
            asked_saved: HashSet::new(),
            last_saved_ask: ago(60),
            seek_drag: None,
            volume_drag: None,
            volume_live: (0, Instant::now()),
            volume_out: Arc::default(),
            dialog: None,
            picking: false,
            dj: Dj::default(),
            last_poll: ago(60),
            poll_pending: false,
            toast: None,
        };

        app.apply_eq();
        let news = crate::news::pending(&mut app.config);
        if !news.is_empty() {
            app.dialog = Some(Dialog::News(news));
        }
        // Pruebas: el sonido de otro programa en lugar del de Soloist.
        #[cfg(feature = "pruebas")]
        if let Some(pid) = std::env::var("MM_SONIDO").ok().and_then(|p| p.parse().ok()) {
            app.audio.attach(pid);
        }
        crate::release::clean();
        // Sesión guardada de una ejecución anterior.
        if let (Some(tokens), false) = (Tokens::load(), app.config.client_id.is_empty()) {
            app.api = Some(Arc::new(Api::new(app.config.client_id.clone(), tokens)));
            app.load_profile();
        }
        // Si soloist.exe se movió, lo buscamos en vez de pedir la ruta.
        if let Some(path) = updater::locate(&app.config.soloist_path) {
            if path != app.config.soloist_path.trim() {
                app.config.soloist_path = path;
                app.config.save();
                app.draft = app.config.clone();
            }
        }
        if app.config.autostart_soloist {
            app.start_soloist();
        }
        if app.setup.is_some() {
            crate::setup::ensure_player(&mut app);
        }
        app
    }

    // ── Utilidades ──

    pub(crate) fn notify(&mut self, text: impl Into<String>, is_error: bool) {
        self.toast = Some((text.into(), is_error, Instant::now()));
    }

    /// Ejecuta `f` con la API en un hilo secundario y manda el resultado a la interfaz.
    fn spawn(&self, f: impl FnOnce(&Api) -> Msg + Send + 'static) {
        self.spawn_stream(move |api, send| send(f(api)));
    }

    /// Como `spawn`, pero puede mandar varios mensajes (listas largas, página a página).
    fn spawn_stream(&self, f: impl FnOnce(&Api, &dyn Fn(Msg)) + Send + 'static) {
        let Some(api) = self.api.clone() else { return };
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            f(&api, &|msg| {
                let _ = tx.send(msg);
                ctx.request_repaint();
            });
        });
    }

    /// Para lo que se ve en pantalla: insiste ante cortes hasta que llegue, o hasta que se
    /// cambie de pantalla (`seq` deja de ser la actual).
    fn spawn_view(&self, seq: u64, f: impl FnOnce(&Api) -> Msg + Send + 'static) {
        self.spawn_view_stream(seq, move |api, send| send(f(api)));
    }

    fn spawn_view_stream(&self, seq: u64, f: impl FnOnce(&Api, &dyn Fn(Msg)) + Send + 'static) {
        let current = self.seq.clone();
        self.spawn_stream(move |api, send| f(&api.patient(move || current.load(Ordering::Relaxed) == seq), send));
    }

    /// ¿Lleva tanto cargando que conviene avisar de que seguimos en ello?
    pub(crate) fn is_slow(&self) -> bool {
        let slow = |t: Instant| t.elapsed() > Duration::from_secs(8);
        (self.loading && slow(self.loading_since)) || (self.profile_pending && slow(self.last_profile))
    }

    fn err(e: anyhow::Error) -> Msg {
        Msg::Error(e.to_string())
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn is_current(&self, seq: u64) -> bool {
        self.seq.load(Ordering::Relaxed) == seq
    }

    /// ¿Mandamos los controles a Soloist (rápido, local) o a la Web API (mando a distancia)?
    pub(crate) fn soloist_in_control(&self) -> bool {
        self.soloist_ready() && self.sol.is_active
    }

    fn soloist_ready(&self) -> bool {
        self.soloist.is_some() && self.sol.connected && self.sol.logged_in
    }

    /// ¿Hay otro dispositivo (móvil, otro PC…) con la sesión de Spotify ahora mismo?
    pub(crate) fn other_device_active(&self) -> bool {
        !self.now.device.is_empty() && self.now.device != self.config.device_name
    }

    /// Soloist listo y sin otro dispositivo activo: los controles van a este PC.
    fn should_use_soloist(&self) -> bool {
        self.soloist_in_control() || (self.soloist_ready() && !self.other_device_active())
    }

    pub(crate) fn user_id(&self) -> &str {
        self.user.as_ref().map(|u| u.id.as_str()).unwrap_or("")
    }

    // ── Sesión ──

    fn load_profile(&mut self) {
        let Some(api) = self.api.clone() else { return };
        self.last_profile = Instant::now();
        self.profile_pending = true;
        self.spawn(move |a| match a.patient(|| true).me() {
            Ok(user) => Msg::LoggedIn(api, user),
            Err(e) => Msg::ProfileFailed(e.to_string()),
        });
    }

    pub(crate) fn login(&mut self) {
        if self.config.client_id.trim().is_empty() {
            self.notify("Primero escribe tu Client ID en Ajustes", true);
            self.navigate(View::Settings);
            return;
        }
        if self.login_pending {
            return;
        }
        self.login_pending = true;
        let client_id = self.config.client_id.trim().to_owned();
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let msg = match auth::login(&client_id) {
                Ok(tokens) => {
                    let api = Arc::new(Api::new(client_id, tokens));
                    match api.me() {
                        Ok(user) => Msg::LoggedIn(api, user),
                        Err(e) => Msg::LoginFailed(e.to_string()),
                    }
                }
                Err(e) => Msg::LoginFailed(e.to_string()),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    pub(crate) fn logout(&mut self) {
        Tokens::delete();
        self.clear_stats();
        self.close_session();
        self.notify("Sesión cerrada", false);
    }

    /// Borra lo apuntado y deja de contar.
    pub(crate) fn clear_stats(&mut self) {
        self.stats.clear();
        if self.config.stats {
            self.config.stats = false;
            self.config.save();
        }
    }

    // ── Carpetas ──

    pub(crate) fn move_to_folder(&mut self, uri: &str, to: Option<usize>) {
        move_to_folder(&mut self.config.folders, uri, to);
        self.config.save();
    }

    pub(crate) fn toggle_folder(&mut self, i: usize) {
        if let Some(f) = self.config.folders.get_mut(i) {
            f.open = !f.open;
            self.config.save();
        }
    }

    pub(crate) fn remove_folder(&mut self, i: usize) {
        if i < self.config.folders.len() {
            self.config.folders.remove(i);
            self.config.save();
        }
    }

    pub(crate) fn save_folder_dialog(&mut self) {
        let Some(Dialog::Folder { at, name, add }) = self.dialog.take() else { return };
        let name = name.trim().to_owned();
        let folders = &mut self.config.folders;
        match at {
            _ if name.is_empty() => return,
            Some(i) => {
                if let Some(f) = folders.get_mut(i) {
                    f.name = name;
                }
            }
            None => {
                folders.push(Folder { name, items: Vec::new(), open: true });
                if let Some(uri) = add {
                    let last = folders.len() - 1;
                    move_to_folder(folders, &uri, Some(last));
                }
            }
        }
        self.config.save();
    }

    fn close_session(&mut self) {
        self.next_seq();
        self.api = None;
        self.user = None;
        self.library.clear();
        self.library_loaded = false;
        self.library_error = None;
        self.profile_pending = false;
        self.search_error = None;
        self.home_cache = None;
        self.dj = Dj::default();
        self.saved.clear();
        self.asked_saved.clear();
        self.content = Content::None;
        self.search = None;
        self.loading = false;
    }

    /// Trata un error de cualquier petición. La sesión caducada no se muestra como error:
    /// deja la app en "vuelve a entrar", que es un solo clic.
    fn handle_error(&mut self, e: String) {
        if e.starts_with(auth::EXPIRED) {
            if self.api.is_some() {
                Tokens::delete();
                self.close_session();
                self.session_expired = true;
            }
        } else {
            self.notify(e, true);
        }
    }

    pub(crate) fn load_library(&mut self) {
        self.library_error = None;
        self.spawn(|api| {
            let api = &api.patient(|| true);
            // En paralelo: son cuatro listas independientes.
            let r = std::thread::scope(|s| {
                let p = s.spawn(|| api.my_playlists());
                let a = s.spawn(|| api.saved_albums());
                let r = s.spawn(|| api.followed_artists());
                let sh = s.spawn(|| api.saved_shows());
                let lost = || anyhow::anyhow!("hilo interrumpido");
                anyhow::Ok(Library {
                    playlists: p.join().map_err(|_| lost())??,
                    albums: a.join().map_err(|_| lost())??,
                    artists: r.join().map_err(|_| lost())??,
                    shows: sh.join().map_err(|_| lost())??,
                })
            });
            match r {
                Ok(l) => Msg::Library(l),
                Err(e) => Msg::LibraryFailed(e.to_string()),
            }
        });
    }

    fn set_library(&mut self, l: Library) {
        let me = self.user_id().to_owned();
        let mut items = Vec::new();
        for p in l.playlists {
            // De las tuyas interesa cuánto hay; de las demás, de quién son.
            let detail = match p.total() {
                Some(1) if p.owner.id == me => "1 canción".to_owned(),
                Some(n) if p.owner.id == me => format!("{n} canciones"),
                _ => p.owner.display_name.clone().unwrap_or(p.owner.id.clone()),
            };
            items.push(LibItem {
                filter: LibFilter::Playlists,
                subtitle: format!("Playlist · {detail}"),
                image: api::pick_image(&p.images, 64),
                editable_id: (p.owner.id == me || p.collaborative).then(|| p.id.clone()),
                own: (p.owner.id == me).then(|| p.public.unwrap_or(false)),
                title: p.name,
                uri: p.uri,
            });
        }
        for a in l.albums {
            items.push(LibItem {
                filter: LibFilter::Albums,
                subtitle: format!("Álbum · {}", api::artist_names(&a.artists)),
                image: api::pick_image(&a.images, 64),
                title: a.name,
                uri: a.uri,
                editable_id: None,
                own: None,
            });
        }
        for a in l.artists {
            items.push(LibItem {
                filter: LibFilter::Artists,
                subtitle: "Artista".into(),
                image: api::pick_image(&a.images, 64),
                title: a.name,
                uri: a.uri,
                editable_id: None,
                own: None,
            });
        }
        for s in l.shows {
            items.push(LibItem {
                filter: LibFilter::Shows,
                subtitle: format!("Podcast · {}", s.publisher.unwrap_or_default()),
                image: api::pick_image(&s.images, 64),
                title: s.name,
                uri: s.uri,
                editable_id: None,
                own: None,
            });
        }
        for i in &items {
            crate::views::need_fonts(&self.ctx, &i.title);
            self.saved.insert(i.uri.clone(), true);
        }
        self.library = items;
        self.library_loaded = true;
        self.library_error = None;
    }

    // ── Soloist ──

    pub(crate) fn start_soloist(&mut self) {
        self.audio.detach();
        self.soloist = None;
        self.sol = SoloistStatus::default();
        if self.config.soloist_api_key.trim().is_empty() {
            self.sol.message = "Falta la API key de Soloist".into();
            return;
        }
        if self.config.soloist_path.trim().is_empty() {
            self.sol.message = "Falta el reproductor Soloist: pulsa «Descargar»".into();
            return;
        }
        let ctx = self.ctx.clone();
        // Canal nuevo en cada arranque: así un "me he cerrado" del Soloist anterior no
        // afecta al que acaba de empezar.
        let (tx, rx) = channel();
        self.sol_rx = Some(rx);
        match Soloist::start(
            self.config.soloist_path.trim(),
            self.config.soloist_api_key.trim(),
            &self.config.device_name,
            &self.config.normalization,
            self.config.exclusive,
            tx,
            move || ctx.request_repaint(),
        ) {
            Ok(s) => {
                self.audio.attach(s.pid());
                self.soloist = Some(s);
                self.sol.message = "Arrancando…".into();
                self.apply_eq();
            }
            Err(e) => {
                self.sol.message = e.to_string();
                self.notify(format!("Reproductor: {e}"), true);
            }
        }
    }

    pub(crate) fn stop_soloist(&mut self) {
        self.audio.detach();
        self.soloist = None;
        self.sol = SoloistStatus { message: "Detenido".into(), ..Default::default() };
    }

    /// Pasa al motor de sonido lo elegido en Ajustes.
    pub(crate) fn apply_eq(&self) {
        self.audio.set_eq((self.config.eq_on && !self.is_exclusive()).then_some(self.config.eq));
    }

    /// El reproductor tiene la salida para él solo: nadie más puede tocar su sonido.
    pub(crate) fn is_exclusive(&self) -> bool {
        self.soloist.as_ref().is_some_and(|s| s.exclusive)
    }

    /// ¿Sale (o saldrá al dar a reproducir) el sonido de este PC? Solo entonces hay nivel que
    /// enseñar.
    pub(crate) fn plays_here(&self) -> bool {
        #[cfg(feature = "pruebas")]
        if std::env::var_os("MM_SONIDO").is_some() {
            return true;
        }
        self.should_use_soloist()
    }

    /// Descarga la última versión oficial de Soloist y, al terminar, la instala y arranca.
    pub(crate) fn update_soloist(&mut self) {
        if self.updating {
            return;
        }
        self.updating = true;
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::SoloistDownloaded(updater::download().map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    fn finish_update(&mut self, r: Result<PathBuf, String>) {
        self.updating = false;
        let result = r.and_then(|new_exe| {
            self.stop_soloist();
            updater::install(&new_exe).map_err(|e| e.to_string())
        });
        match result {
            Ok(path) => {
                self.config.soloist_path = path.to_string_lossy().into_owned();
                self.config.save();
                self.draft.soloist_path = self.config.soloist_path.clone();
                self.update_failed_at = None;
                if self.setup.is_none() {
                    self.notify("Reproductor actualizado", false);
                }
            }
            Err(e) => {
                self.update_failed_at = Some(Instant::now());
                self.notify(format!("No se pudo actualizar el reproductor: {e}"), true);
            }
        }
        if self.soloist.is_none() {
            self.start_soloist();
        }
    }

    fn handle_soloist(&mut self, e: SoloistEvent) {
        match e {
            SoloistEvent::Connected => {
                self.sol.connected = true;
                self.sol.message.clear();
                self.sol.days_left = soloist::days_left();
            }
            SoloistEvent::Stopped(reason) => {
                // Si murió el proceso, `tick` verá su código de salida y decidirá.
                self.sol.connected = false;
                self.sol.is_active = false;
                self.sol.message = reason;
            }
            SoloistEvent::Auth { logged_in, is_active } => {
                self.sol.logged_in = logged_in;
                self.sol.is_active = is_active;
                if is_active {
                    self.now.device = self.config.device_name.clone();
                    if let Some(s) = &self.soloist {
                        s.send(SoloistCommand::GetState);
                        s.send(SoloistCommand::GetQueue);
                    }
                } else {
                    // Otro dispositivo tomó el control: preguntamos cuál enseguida.
                    self.last_poll = ago(60);
                }
            }
            SoloistEvent::Track(t) => {
                if t.uri.is_empty() {
                    return;
                }
                if self.sleep == Some(Sleep::EndOfTrack) && !self.now.uri.is_empty() && t.uri != self.now.uri {
                    self.sleep = None;
                    if let Some(s) = &self.soloist {
                        s.send(SoloistCommand::Pause);
                    }
                }
                crate::views::need_fonts(&self.ctx, &t.name);
                crate::views::need_fonts(&self.ctx, &t.artists);
                self.now.uri = t.uri;
                self.now.title = t.name;
                self.now.artists = t.artists;
                self.now.artist_links = t.artist_links;
                self.now.album = t.album;
                self.now.album_uri = t.album_uri;
                self.now.cover_large = t.cover_large.or_else(|| t.cover.clone());
                self.now.cover = t.cover;
                self.now.duration_ms = t.duration_ms;
                self.now.device = self.config.device_name.clone();
            }
            SoloistEvent::Context(c) => {
                self.now.context_uri = c.uri;
                self.now.context_name = c.name;
            }
            SoloistEvent::Quality(q) => self.now.quality = q,
            SoloistEvent::Status(s) => {
                let playing = s == "playing" || s == "buffering";
                self.now.set_playing(playing);
            }
            SoloistEvent::Position { position_ms, advancing } => {
                self.now.set_position(position_ms);
                self.now.playing = advancing;
            }
            // Mientras se arrastra manda la barra.
            SoloistEvent::Volume(_) if self.volume_drag.is_some() => {}
            SoloistEvent::Volume(v) => self.now.volume = v,
            SoloistEvent::Options { shuffle, repeat } => {
                self.now.shuffle = shuffle;
                self.now.repeat = Repeat::from_str(&repeat);
            }
            SoloistEvent::Queue { previous, upcoming } => {
                self.previous = previous;
                self.set_queue(upcoming);
            }
            SoloistEvent::Error(m) => self.notify(format!("Reproductor: {m}"), true),
        }
    }

    fn set_queue(&mut self, q: Vec<Entity>) {
        for e in &q {
            crate::views::need_fonts(&self.ctx, &e.name);
            crate::views::need_fonts(&self.ctx, &e.artists);
        }
        self.queue = q;
    }

    // ── Versiones nuevas de MicroMusic ──

    pub(crate) fn check_updates(&mut self, asked: bool) {
        self.last_check = Some(Instant::now());
        if self.checking || matches!(self.update, Update::Downloading(..)) {
            return;
        }
        self.checking = true;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Release(crate::release::check().map_err(|e| e.to_string()), asked));
            ctx.request_repaint();
        });
    }

    pub(crate) fn install_update(&mut self) {
        let r = match &self.update {
            Update::Available(r) | Update::Failed(r, _) => r.clone(),
            _ => return,
        };
        if !crate::release::installed() {
            self.show_update = false;
            if open::that(&r.page).is_err() {
                self.notify("No se pudo abrir el navegador", true);
            }
            return;
        }
        let progress = Arc::new(AtomicU32::new(0));
        self.update = Update::Downloading(r.clone(), progress.clone());
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::InstallerReady(crate::release::download(&r, &progress).map_err(|e| e.to_string())));
            ctx.request_repaint();
        });
    }

    fn finish_app_update(&mut self, result: Result<PathBuf, String>) {
        let launched = result.and_then(|p| crate::release::launch(&p).map_err(|e| e.to_string()));
        match (launched, std::mem::replace(&mut self.update, Update::None)) {
            // El instalador espera a que nos cerremos y vuelve a abrir la app.
            (Ok(()), _) => self.ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            (Err(e), Update::Downloading(r, _)) => {
                self.update = Update::Failed(r, e);
                self.show_update = true;
            }
            _ => {}
        }
    }

    // ── Navegación y carga de datos ──

    pub(crate) fn navigate(&mut self, view: View) {
        self.show_now = false;
        if self.view != view {
            self.history.push(self.view.clone());
            self.forward.clear();
            if self.history.len() > 50 {
                self.history.remove(0);
            }
        }
        self.view = view;
        self.enter_view();
    }

    pub(crate) fn back(&mut self) {
        if self.show_now {
            self.show_now = false;
        } else if let Some(v) = self.history.pop() {
            self.forward.push(std::mem::replace(&mut self.view, v));
            self.enter_view();
        }
    }

    pub(crate) fn go_forward(&mut self) {
        if let Some(v) = self.forward.pop() {
            self.history.push(std::mem::replace(&mut self.view, v));
            self.enter_view();
        }
    }

    pub(crate) fn can_go_back(&self) -> bool {
        !self.history.is_empty() || self.show_now
    }
    pub(crate) fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    fn enter_view(&mut self) {
        // Liberamos las carátulas de la pantalla anterior para mantener baja la RAM.
        self.filter.clear();
        self.sort = Sort::Default;
        self.sort_desc = false;
        self.focus_search = self.view == View::Search;
        self.content = Content::None;
        self.load_view();
    }

    /// Botón "Recargar" de la pantalla de error.
    pub(crate) fn reload(&mut self) {
        self.content = Content::None;
        self.library_error = None;
        if self.user.is_some() {
            if !self.library_loaded {
                self.load_library();
            }
        } else if !self.profile_pending {
            self.load_profile();
        }
        self.load_view();
    }

    pub(crate) fn load_view(&mut self) {
        let seq = self.next_seq();
        if self.api.is_none() {
            self.loading = false;
            return;
        }
        self.loading = true;
        self.loading_since = Instant::now();
        match self.view.clone() {
            View::Home => {
                if let Some((at, c)) = &self.home_cache {
                    if at.elapsed() < Duration::from_secs(300) {
                        self.content = c.clone();
                        self.loading = false;
                        return;
                    }
                }
                self.spawn_view(seq, move |api| {
                    // Las tres listas a la vez. Sin el permiso nuevo, "lo más escuchado" falla:
                    // mostramos el resto.
                    let (recent, top_tracks, top_artists) = std::thread::scope(|s| {
                        let t = s.spawn(|| api.top_tracks("short_term").unwrap_or_default());
                        let a = s.spawn(|| api.top_artists("short_term").unwrap_or_default());
                        (api.recently_played(), t.join().unwrap_or_default(), a.join().unwrap_or_default())
                    });
                    match recent {
                        Ok(recent) => Msg::Content(seq, Content::Home { recent, top_tracks, top_artists }),
                        Err(e) => Msg::LoadFailed(seq, e.to_string()),
                    }
                })
            }
            View::Top => {
                let range = self.top_range;
                self.spawn_view(seq, move |api| match api.top_tracks(range) {
                    Ok(tracks) => Msg::Content(
                        seq,
                        Content::Tracks(TrackList {
                            title: "Lo que más escuchas".into(),
                            tracks,
                            show_album: true,
                            ..Default::default()
                        }),
                    ),
                    Err(e) => Msg::LoadFailed(seq, e.to_string()),
                })
            }
            View::Liked => {
                let list = TrackList {
                    title: "Canciones que te gustan".into(),
                    context_uri: Some(format!("spotify:user:{}:collection", self.user_id())),
                    show_album: true,
                    ..Default::default()
                };
                self.stream_list(seq, list, |api, f| api.liked_tracks(f));
            }
            View::Episodes => self.spawn_view(seq, move |api| match api.saved_episodes() {
                Ok(tracks) => Msg::Content(
                    seq,
                    Content::Tracks(TrackList {
                        title: "Tus episodios".into(),
                        subtitle: match tracks.len() {
                            0 => String::new(),
                            1 => "1 episodio guardado".into(),
                            n => format!("{n} episodios guardados"),
                        },
                        kind: ListKind::Show,
                        tracks,
                        ..Default::default()
                    }),
                ),
                Err(e) => Msg::LoadFailed(seq, e.to_string()),
            }),
            View::Playlist(id) => {
                let me = self.user_id().to_owned();
                let current = self.seq.clone();
                self.spawn_view_stream(seq, move |api, send| {
                    let meta = match api.playlist(&id) {
                        Ok(m) => m,
                        Err(e) => return send(Msg::LoadFailed(seq, e.to_string())),
                    };
                    let owner = meta.owner.display_name.clone().unwrap_or(meta.owner.id.clone());
                    let owned = meta.owner.id == me;
                    let description = plain_text(meta.description.as_deref().unwrap_or(""));
                    let mut list = TrackList {
                        kind: ListKind::Playlist {
                            id: id.clone(),
                            editable: owned || meta.collaborative,
                            owned,
                            public: meta.public.unwrap_or(false),
                            description: description.clone(),
                        },
                        title: meta.name.clone(),
                        subtitle: format!("Playlist de {owner}"),
                        description,
                        image: api::pick_image(&meta.images, 200),
                        context_uri: Some(meta.uri.clone()),
                        show_album: true,
                        total: meta.total(),
                        ..Default::default()
                    };
                    send(Msg::Content(seq, Content::Tracks(list.clone())));
                    let r = api.playlist_tracks(&id, &mut |tracks, _| {
                        send(Msg::Append(seq, tracks));
                        current.load(Ordering::Relaxed) == seq
                    });
                    match r {
                        Ok(true) => {}
                        Ok(false) => {
                            list.note = Some(
                                "Spotify no deja ver las canciones de esta playlist, pero puedes \
                                 reproducirla entera y ver en la cola lo que viene."
                                    .into(),
                            );
                            send(Msg::Content(seq, Content::Tracks(list)));
                        }
                        Err(e) => return send(Msg::LoadFailed(seq, e.to_string())),
                    }
                    send(Msg::Loaded(seq));
                })
            }
            View::Album(id) => self.spawn_view(seq, move |api| match api.album(&id) {
                Ok((album, tracks)) => {
                    let year: String = album.release_date.as_deref().unwrap_or("").chars().take(4).collect();
                    let minutes = tracks.iter().map(|t| t.duration_ms).sum::<u64>() / 60_000;
                    let artists = api::artist_names(&album.artists);
                    Msg::Content(
                        seq,
                        Content::Tracks(TrackList {
                            kind: ListKind::Album,
                            title: album.name.clone(),
                            subtitle: format!("{artists} · {year} · {} canciones · {minutes} min", tracks.len()),
                            image: api::pick_image(&album.images, 200),
                            context_uri: Some(album.uri.clone()),
                            tracks: tracks
                                .into_iter()
                                .map(|mut t| {
                                    // Las canciones de un álbum no traen el álbum: lo añadimos.
                                    t.album.get_or_insert_with(|| album.clone());
                                    t
                                })
                                .collect(),
                            ..Default::default()
                        }),
                    )
                }
                Err(e) => Msg::LoadFailed(seq, e.to_string()),
            }),
            View::Artist(id) => self.spawn_view(seq, move |api| {
                let artist = match api.artist(&id) {
                    Ok(a) => a,
                    Err(e) => return Msg::LoadFailed(seq, e.to_string()),
                };
                let popular = api.artist_popular(&artist).unwrap_or_default();
                match api.artist_albums(&id) {
                    Ok(albums) => Msg::Content(seq, Content::Artist { artist, popular, albums }),
                    Err(e) => Msg::LoadFailed(seq, e.to_string()),
                }
            }),
            View::Show(id) => {
                let current = self.seq.clone();
                self.spawn_view_stream(seq, move |api, send| {
                    let show = match api.show(&id) {
                        Ok(s) => s,
                        Err(e) => return send(Msg::LoadFailed(seq, e.to_string())),
                    };
                    let publisher = show.publisher.clone().unwrap_or_default();
                    send(Msg::Content(
                        seq,
                        Content::Tracks(TrackList {
                            kind: ListKind::Show,
                            title: show.name.clone(),
                            subtitle: if publisher.is_empty() { "Podcast".into() } else { format!("Podcast · {publisher}") },
                            description: show.description.clone().unwrap_or_default(),
                            image: api::pick_image(&show.images, 200),
                            context_uri: Some(show.uri.clone()),
                            ..Default::default()
                        }),
                    ));
                    let r = api.show_episodes(&show, &mut |t, _| {
                        send(Msg::Append(seq, t));
                        current.load(Ordering::Relaxed) == seq
                    });
                    send(match r {
                        Ok(()) => Msg::Loaded(seq),
                        Err(e) => Msg::LoadFailed(seq, e.to_string()),
                    });
                })
            }
            View::Search => {
                self.loading = false;
                // Al volver a una búsqueda que no llegó a terminar, se repite.
                if self.search.is_none() {
                    self.search_done.0.clear();
                    self.run_search();
                }
            }
            View::Dj => {
                self.loading = false;
                if self.dj.blocks.is_empty() {
                    self.mix_dj();
                }
            }
            View::Profile => {
                let range = self.top_range;
                self.spawn_view(seq, move |api| {
                    let (tracks, artists) = std::thread::scope(|s| {
                        let t = s.spawn(|| api.top_tracks(range));
                        let artists = api.top_artists(range);
                        (t.join().unwrap_or_else(|_| Err(anyhow::anyhow!("hilo interrumpido"))), artists)
                    });
                    match (tracks, artists) {
                        (Ok(top_tracks), Ok(top_artists)) => Msg::Content(seq, Content::Profile { top_tracks, top_artists }),
                        (Err(e), _) | (_, Err(e)) => Msg::LoadFailed(seq, e.to_string()),
                    }
                })
            }
            View::Library | View::Stats | View::Settings => self.loading = false,
        }
    }

    /// Muestra la lista en cuanto llega la primera página y va añadiendo el resto.
    fn stream_list(
        &self,
        seq: u64,
        list: TrackList,
        load: impl FnOnce(&Api, &mut dyn FnMut(Vec<Track>, Option<u32>) -> bool) -> anyhow::Result<()> + Send + 'static,
    ) {
        let current = self.seq.clone();
        self.spawn_view_stream(seq, move |api, send| {
            let mut head = Some(list);
            let r = load(api, &mut |tracks, total| {
                if let Some(mut l) = head.take() {
                    l.total = total;
                    send(Msg::Content(seq, Content::Tracks(l)));
                }
                send(Msg::Append(seq, tracks));
                current.load(Ordering::Relaxed) == seq
            });
            send(match r {
                Ok(()) => Msg::Loaded(seq),
                Err(e) => Msg::LoadFailed(seq, e.to_string()),
            });
        });
    }

    /// Índices de las canciones que se ven tras aplicar filtro y orden.
    pub(crate) fn visible_tracks(&mut self) -> &[usize] {
        let Content::Tracks(list) = &self.content else {
            self.visible.clear();
            self.visible_key.0 = u64::MAX;
            return &self.visible;
        };
        let key = (self.seq.load(Ordering::Relaxed), list.tracks.len(), self.filter.clone(), self.sort, self.sort_desc);
        if key != self.visible_key {
            self.visible = arrange(&list.tracks, &self.filter, self.sort, self.sort_desc);
            self.visible_key = key;
        }
        &self.visible
    }

    // ── Búsqueda ──

    /// Llamar al cambiar el texto: busca sola cuando el usuario deja de escribir.
    pub(crate) fn search_changed(&mut self) {
        self.search_typed = Some(Instant::now());
        self.ctx.request_repaint_after(Duration::from_millis(400));
    }

    pub(crate) fn run_search(&mut self) {
        self.search_typed = None;
        let q = self.search_query.trim().to_owned();
        if q.is_empty() {
            self.search = None;
            self.search_error = None;
            self.search_done.0.clear();
            return;
        }
        if self.search_done == (q.clone(), self.search_tab) {
            return;
        }
        self.search_done = (q, self.search_tab);
        self.fetch_search(0);
    }

    pub(crate) fn search_next_page(&mut self) {
        let n = self.search.as_ref().map_or(0, |r| match self.search_tab {
            SearchTab::All => 0,
            SearchTab::Tracks => r.tracks.as_ref().map_or(0, |p| p.items.len()),
            SearchTab::Artists => r.artists.as_ref().map_or(0, |p| p.items.len()),
            SearchTab::Albums => r.albums.as_ref().map_or(0, |p| p.items.len()),
            SearchTab::Playlists => r.playlists.as_ref().map_or(0, |p| p.items.len()),
            SearchTab::Shows => r.shows.as_ref().map_or(0, |p| p.items.len()),
            SearchTab::Episodes => r.episodes.as_ref().map_or(0, |p| p.items.len()),
        });
        if n > 0 && !self.loading {
            self.fetch_search(n);
        }
    }

    fn fetch_search(&mut self, offset: usize) {
        if self.api.is_none() {
            return;
        }
        let seq = self.next_seq();
        self.loading = true;
        self.loading_since = Instant::now();
        self.search_error = None;
        if offset == 0 {
            self.search = None;
            self.search_more = false;
        }
        let (q, types) = (self.search_done.0.clone(), self.search_tab.types());
        self.spawn_view(seq, move |api| match api.search(&q, types, offset) {
            Ok(results) => Msg::Search { seq, results, append: offset > 0 },
            Err(e) => Msg::LoadFailed(seq, e.to_string()),
        });
    }

    /// Guarda la búsqueda en "recientes" (al abrir o reproducir un resultado).
    pub(crate) fn remember_search(&mut self) {
        let q = self.search_done.0.clone();
        if q.is_empty() || self.config.recent_searches.first() == Some(&q) {
            return;
        }
        self.config.recent_searches.retain(|s| *s != q);
        self.config.recent_searches.insert(0, q);
        self.config.recent_searches.truncate(10);
        self.config.save();
    }

    fn set_search(&mut self, new: SearchResults, append: bool) {
        fn join<T>(old: &mut Option<api::Paging<T>>, new: Option<api::Paging<T>>) {
            if let (Some(o), Some(mut n)) = (old.as_mut(), new) {
                o.items.append(&mut n.items);
                o.next = n.next;
            }
        }
        let names = new.tracks.iter().flat_map(|p| p.items.iter()).chain(new.episodes.iter().flat_map(|p| p.items.iter().flatten()));
        for t in names {
            self.fonts_for(t);
        }
        for a in new.artists.iter().flat_map(|p| p.items.iter().flatten()) {
            crate::views::need_fonts(&self.ctx, &a.name);
        }
        match (&mut self.search, append) {
            (Some(old), true) => {
                join(&mut old.tracks, new.tracks);
                join(&mut old.artists, new.artists);
                join(&mut old.albums, new.albums);
                join(&mut old.playlists, new.playlists);
                join(&mut old.shows, new.shows);
                join(&mut old.episodes, new.episodes);
            }
            _ => self.search = Some(new),
        }
        let r = self.search.as_ref();
        self.search_more = r.is_some_and(|r| match self.search_tab {
            SearchTab::All => false,
            SearchTab::Tracks => r.tracks.as_ref().is_some_and(|p| p.next.is_some()),
            SearchTab::Artists => r.artists.as_ref().is_some_and(|p| p.next.is_some()),
            SearchTab::Albums => r.albums.as_ref().is_some_and(|p| p.next.is_some()),
            SearchTab::Playlists => r.playlists.as_ref().is_some_and(|p| p.next.is_some()),
            SearchTab::Shows => r.shows.as_ref().is_some_and(|p| p.next.is_some()),
            SearchTab::Episodes => r.episodes.as_ref().is_some_and(|p| p.next.is_some()),
        });
    }

    fn fonts_for(&self, t: &Track) {
        crate::views::need_fonts(&self.ctx, &t.name);
        for a in &t.artists {
            crate::views::need_fonts(&self.ctx, &a.name);
        }
    }

    // ── Reproducción ──

    pub(crate) fn play(&mut self, req: PlayReq) {
        if self.api.is_none() {
            self.notify("Inicia sesión para reproducir", true);
            return;
        }
        self.dj.on = req.dj;
        if let Some(on) = req.shuffle {
            self.now.shuffle = on;
        }
        // Si está sonando en otro dispositivo, seguimos ahí; si no, suena en este PC.
        let stay = self.other_device_active() && self.now.playing;
        let device_name = (self.soloist_ready() && !stay).then(|| self.config.device_name.clone());
        // URI que Soloist puede reproducir directamente si la Web API falla.
        let fallback = req
            .offset
            .clone()
            .or_else(|| req.uris.first().cloned())
            .or_else(|| req.context_uri.clone())
            .unwrap_or_default();
        let cached = self.sol_device.clone();
        self.spawn(move |api| {
            let mut last = String::new();
            // Dos intentos: el id recordado puede haber cambiado.
            for attempt in 0..2 {
                let device = match &device_name {
                    None => None,
                    Some(name) => {
                        let known = cached.lock().ok().and_then(|c| c.clone()).filter(|_| attempt == 0);
                        let id = known.or_else(|| api.find_device(name).ok().flatten());
                        if let Ok(mut c) = cached.lock() {
                            c.clone_from(&id);
                        }
                        if id.is_none() {
                            last = "404: el reproductor aún no aparece en Spotify".into();
                            continue;
                        }
                        id
                    }
                };
                let dev = device.as_deref();
                if let Some(on) = req.shuffle {
                    let _ = api.shuffle_on(dev, on);
                }
                let mut r = match &req.context_uri {
                    Some(c) => api.play(dev, Some(c), None, req.offset.as_deref(), req.position_ms),
                    None => api.play(dev, None, Some(&req.uris), None, req.position_ms),
                };
                if r.is_err() && req.context_uri.is_some() && !req.uris.is_empty() {
                    r = api.play(dev, None, Some(&req.uris), None, req.position_ms);
                }
                match r {
                    Ok(()) => return Msg::Info(String::new()),
                    Err(e) => last = e.to_string(),
                }
                if device_name.is_none() {
                    break;
                }
            }
            Msg::PlayFallback(fallback, last)
        });
        self.last_poll = ago(2);
    }

    /// Reproduce la canción `pos` de una lista ya ordenada. `context` solo si la lista se ve
    /// en su orden original; si no, se respeta el orden que el usuario tiene en pantalla.
    pub(crate) fn play_tracks(&mut self, tracks: &[&Track], pos: usize, context: Option<String>) {
        let Some(first) = tracks.get(pos) else { return };
        let uris = tracks[pos..].iter().filter(|t| !t.is_local).take(MAX_URIS).map(|t| t.uri.clone()).collect();
        // Los episodios siguen por donde se dejaron.
        let position_ms = first
            .resume_point
            .as_ref()
            .filter(|r| first.is_episode() && !r.fully_played)
            .map_or(0, |r| r.resume_position_ms);
        self.play(PlayReq { offset: context.is_some().then(|| first.uri.clone()), context_uri: context, uris, position_ms, ..Default::default() });
    }

    // ── DJ ──

    /// Prepara una mezcla, o la continuación de la que hay.
    pub(crate) fn mix_dj(&mut self) {
        if self.dj.loading || self.user.is_none() {
            return;
        }
        self.dj.loading = true;
        self.dj.error = None;
        let similar = self.config.similar_artists;
        let used = self.dj.tracks().map(|t| t.uri.clone()).collect();
        self.spawn(move |api| Msg::Dj(dj::mix(&api.patient(|| true), similar, used).map_err(|e| e.to_string())));
    }

    /// Botón "Mezclar de nuevo".
    pub(crate) fn remix_dj(&mut self) {
        if !self.dj.loading {
            // Lo que ya suena sigue sonando, pero deja de ser esta mezcla.
            self.dj = Dj::default();
            self.mix_dj();
        }
    }

    pub(crate) fn play_dj(&mut self, from: usize) {
        if self.dj.blocks.is_empty() {
            self.dj.autoplay = true;
            self.mix_dj();
            return;
        }
        let uris: Vec<String> = self.dj.tracks().skip(from).take(MAX_URIS).map(|t| t.uri.clone()).collect();
        if uris.is_empty() {
            return;
        }
        self.dj.sent = from + uris.len();
        self.dj.at = None;
        self.play(PlayReq { uris, shuffle: Some(false), dj: true, ..Default::default() });
    }

    /// "Cambiar de ambiente": salta al bloque siguiente.
    pub(crate) fn next_dj_block(&mut self) {
        let next = self.dj.at.and_then(|i| self.dj.block_of(i)).map_or(0, |(_, end)| end);
        if next < self.dj.tracks().count() {
            self.play_dj(next);
        } else {
            self.dj.autoplay = true;
            self.mix_dj();
            self.notify("Preparando más música…", false);
        }
    }

    fn set_dj(&mut self, r: Result<Vec<Block>, String>) {
        self.dj.loading = false;
        let autoplay = std::mem::take(&mut self.dj.autoplay);
        match r {
            Ok(blocks) => {
                for b in &blocks {
                    crate::views::need_fonts(&self.ctx, &b.title);
                    b.tracks.iter().for_each(|t| self.fonts_for(t));
                }
                let first_new = self.dj.tracks().count();
                self.dj.blocks.extend(blocks);
                if autoplay {
                    self.play_dj(first_new);
                }
            }
            Err(e) if e.starts_with(auth::EXPIRED) => self.handle_error(e),
            Err(e) => self.dj.error = Some(friendly(&e)),
        }
    }

    /// Sigue lo que suena: presenta cada bloque y alarga la mezcla antes de que se acabe.
    fn follow_dj(&mut self) {
        if !self.dj.on {
            return;
        }
        let current = self.dj.at.and_then(|i| self.dj.tracks().nth(i)).map(|t| &t.uri);
        if current != Some(&self.now.uri) {
            let before = self.dj.at.and_then(|i| self.dj.block_of(i)).map(|b| b.0);
            // Una canción de la cola, por ejemplo: el DJ espera a que vuelva la suya.
            let Some(at) = self.dj.find(&self.now.uri) else { return };
            self.dj.at = Some(at);
            if let Some((b, _)) = self.dj.block_of(at).filter(|(b, _)| Some(*b) != before) {
                if self.view != View::Dj {
                    self.notify(format!("Tu DJ: {}", self.dj.blocks[b].title), false);
                }
            }
        }
        let Some(at) = self.dj.at else { return };
        let total = self.dj.tracks().count();
        let last_block = self.dj.block_of(at).is_some_and(|(b, _)| b + 1 == self.dj.blocks.len());
        if last_block && self.dj.error.is_none() {
            self.mix_dj();
        }
        // La cola suena antes que el resto de la lista: se añade solo al llegar a la última.
        if at + 1 >= self.dj.sent && total > self.dj.sent {
            let uris: Vec<String> = self.dj.tracks().skip(self.dj.sent).map(|t| t.uri.clone()).collect();
            self.dj.sent = total;
            match &self.soloist {
                Some(s) if self.soloist_in_control() => {
                    uris.into_iter().for_each(|u| s.send(SoloistCommand::AddToQueue(u)));
                    s.send(SoloistCommand::GetQueue);
                }
                _ => self.spawn(move |api| match uris.iter().try_for_each(|u| api.queue(u)) {
                    Ok(()) => Msg::Info(String::new()),
                    Err(e) => Self::err(e),
                }),
            }
        }
    }

    pub(crate) fn play_visible(&mut self, pos: usize) {
        let order = self.visible_tracks().to_vec();
        let plain = self.filter.is_empty() && self.sort == Sort::Default;
        let Content::Tracks(list) = std::mem::replace(&mut self.content, Content::None) else { return };
        let tracks: Vec<&Track> = order.iter().filter_map(|i| list.tracks.get(*i)).collect();
        self.play_tracks(&tracks, pos, list.context_uri.clone().filter(|_| plain));
        self.content = Content::Tracks(list);
    }

    pub(crate) fn add_to_queue(&mut self, uri: String) {
        // Soloist solo acepta canciones en su cola local; los episodios van por la Web API.
        if self.soloist_in_control() && uri.starts_with("spotify:track:") {
            if let Some(s) = &self.soloist {
                s.send(SoloistCommand::AddToQueue(uri));
                s.send(SoloistCommand::GetQueue);
            }
            self.notify("Añadida a la cola", false);
        } else {
            self.spawn(move |api| match api.queue(&uri) {
                Ok(()) => Msg::Info("Añadida a la cola".into()),
                Err(e) => Self::err(e),
            });
        }
    }

    /// Salta hasta la canción `index` de la cola.
    pub(crate) fn skip_to(&mut self, index: usize) {
        if self.soloist_in_control() {
            if let Some(s) = &self.soloist {
                for _ in 0..=index {
                    s.send(SoloistCommand::Next);
                }
            }
        } else {
            self.spawn(move |api| {
                for _ in 0..=index {
                    if let Err(e) = api.next() {
                        return Self::err(e);
                    }
                }
                Msg::Info(String::new())
            });
        }
    }

    pub(crate) fn toggle_mute(&mut self) {
        if self.now.volume > 0 {
            self.volume_before_mute = self.now.volume;
            self.control(Ctl::Volume(0));
        } else {
            self.control(Ctl::Volume(self.volume_before_mute.max(5)));
        }
    }

    /// Cambia el volumen mientras se arrastra la barra. Al soltar llega `Ctl::Volume`.
    pub(crate) fn volume_live(&mut self, v: u8) {
        const EVERY: Duration = Duration::from_millis(50);
        if v == self.volume_live.0 {
            return;
        }
        if self.volume_live.1.elapsed() < EVERY {
            self.ctx.request_repaint_after(EVERY);
            return;
        }
        self.volume_live = (v, Instant::now());
        if !self.should_use_soloist() {
            self.send_volume(v);
        } else if let Some(s) = self.soloist.as_ref().filter(|_| self.sol.is_active) {
            s.send(SoloistCommand::Volume(v));
        }
    }

    /// Volumen de otro dispositivo, por la Web API.
    fn send_volume(&self, v: u8) {
        const PAUSE: Duration = Duration::from_millis(250);
        if self.api.is_none() {
            return;
        }
        let mut out = lock(&self.volume_out);
        out.next = Some(v);
        if std::mem::replace(&mut out.busy, true) {
            return; // el envío en marcha lo recogerá
        }
        let out = self.volume_out.clone();
        self.spawn(move |api| {
            let mut last = Ok(());
            loop {
                let v = {
                    let mut out = lock(&out);
                    out.busy = out.next.is_some();
                    match out.next.take() {
                        Some(v) => v,
                        None => return Self::control_result(last),
                    }
                };
                last = api.volume(v);
                std::thread::sleep(PAUSE);
            }
        });
    }

    fn control_result(r: anyhow::Result<()>) -> Msg {
        match r {
            Ok(()) => Msg::Info(String::new()),
            Err(e) if e.to_string().contains("404") => Msg::Error("No hay ningún dispositivo de Spotify activo.".into()),
            Err(e) => Self::err(e),
        }
    }

    pub(crate) fn control(&mut self, c: Ctl) {
        // Como en Spotify: «anterior» vuelve al principio si la canción ya está empezada.
        let c = if matches!(c, Ctl::Prev) && self.now.position() > 3000 { Ctl::Seek(0) } else { c };
        // Actualización optimista para que la interfaz responda al instante.
        match &c {
            Ctl::TogglePlay => {
                let p = !self.now.playing;
                self.now.set_playing(p);
            }
            Ctl::Seek(ms) => self.now.set_position(*ms),
            Ctl::Volume(v) => self.now.volume = *v,
            Ctl::Shuffle(on) => self.now.shuffle = *on,
            Ctl::Repeat(r) => self.now.repeat = *r,
            Ctl::Next | Ctl::Prev => {}
        }

        if self.should_use_soloist() {
            let Some(s) = &self.soloist else { return };
            if !self.sol.is_active {
                // Tiene la sesión pero no es el dispositivo activo: lo activamos.
                s.send(SoloistCommand::Activate);
                if matches!(c, Ctl::TogglePlay) && self.now.playing && !self.now.uri.is_empty() {
                    s.send(SoloistCommand::Play(Some(self.now.uri.clone())));
                    if self.now.position() > 0 {
                        s.send(SoloistCommand::Seek(self.now.position()));
                    }
                    return;
                }
            }
            s.send(match c {
                Ctl::TogglePlay if self.now.playing => SoloistCommand::Play(None),
                Ctl::TogglePlay => SoloistCommand::Pause,
                Ctl::Next => SoloistCommand::Next,
                Ctl::Prev => SoloistCommand::Prev,
                Ctl::Seek(ms) => SoloistCommand::Seek(ms),
                Ctl::Volume(v) => SoloistCommand::Volume(v),
                Ctl::Shuffle(on) => SoloistCommand::Shuffle(on),
                Ctl::Repeat(r) => SoloistCommand::Repeat(r.as_str().to_owned()),
            });
            return;
        }

        if self.api.is_none() {
            return;
        }
        if let Ctl::Volume(v) = c {
            return self.send_volume(v);
        }
        let playing = self.now.playing;
        self.spawn(move |api| {
            Self::control_result(match c {
                Ctl::TogglePlay if playing => api.resume(),
                Ctl::TogglePlay => api.pause(),
                Ctl::Next => api.next(),
                Ctl::Prev => api.previous(),
                Ctl::Seek(ms) => api.seek(ms),
                Ctl::Volume(v) => api.volume(v),
                Ctl::Shuffle(on) => api.shuffle(on),
                Ctl::Repeat(r) => api.repeat(r.as_str()),
            })
        });
        self.last_poll = Instant::now().checked_sub(Duration::from_millis(2300)).unwrap_or_else(Instant::now);
    }

    fn media_key(&mut self, k: MediaKey) {
        match k {
            MediaKey::Play if !self.now.playing => self.control(Ctl::TogglePlay),
            MediaKey::Pause if self.now.playing => self.control(Ctl::TogglePlay),
            MediaKey::Toggle => self.control(Ctl::TogglePlay),
            MediaKey::Next => self.control(Ctl::Next),
            MediaKey::Prev => self.control(Ctl::Prev),
            MediaKey::Seek(ms) => self.control(Ctl::Seek(ms)),
            MediaKey::SeekBy(d) => self.control(Ctl::Seek(self.now.position().saturating_add_signed(d))),
            _ => {}
        }
    }

    // ── Biblioteca y playlists ──

    /// Guarda o quita de la biblioteca cualquier cosa: canción, álbum, artista, podcast…
    pub(crate) fn set_saved(&mut self, uri: String, saved: bool) {
        self.saved.insert(uri.clone(), saved);
        let in_library = !uri.starts_with("spotify:track:") && !uri.starts_with("spotify:episode:");
        self.spawn_stream(move |api, send| match api.set_saved(&uri, saved) {
            Ok(()) if in_library => {
                send(Msg::LibraryChanged(if saved { "Añadido a tu biblioteca" } else { "Quitado de tu biblioteca" }.into()))
            }
            Ok(()) => {}
            Err(e) => {
                send(Msg::Saved(vec![(uri, !saved)]));
                send(Self::err(e));
            }
        });
    }

    pub(crate) fn save_playlist_dialog(&mut self) {
        let Some(Dialog::Playlist(f)) = self.dialog.take() else { return };
        let PlaylistForm { id, name, description, public, add, picture, .. } = f;
        let name = name.trim().to_owned();
        // La imagen va aparte: si falla, la playlist se queda igualmente guardada.
        let send_picture = move |api: &Api, id: &str| -> Option<String> {
            let e = api.set_playlist_image(id, &picture?.0).err().map(|e| e.to_string());
            if e.is_none() {
                // Spotify tarda un momento en servir la nueva.
                std::thread::sleep(Duration::from_millis(1500));
            }
            e.map(|e| if e.contains("scope") { "falta tu permiso: pulsa «Renovar acceso»".into() } else { e })
        };
        self.spawn(move |api| match id {
            Some(id) => match api.edit_playlist(&id, &name, description.trim(), public) {
                Ok(()) => Msg::ContentChanged(match send_picture(api, &id) {
                    None => "Playlist actualizada".into(),
                    Some(e) => format!("Error con la imagen: {e}"),
                }),
                Err(e) => Self::err(e),
            },
            None => {
                let created = api.create_playlist(&name, description.trim(), public).and_then(|p| {
                    if !add.is_empty() {
                        api.add_to_playlist(&p.id, &add)?;
                    }
                    Ok(p)
                });
                match created {
                    Ok(p) => {
                        let e = send_picture(api, &p.id);
                        Msg::PlaylistCreated(p, e)
                    }
                    Err(e) => Self::err(e),
                }
            }
        });
    }

    /// Abre el selector de archivos para la portada, o usa el archivo soltado en la ventana.
    pub(crate) fn pick_picture(&mut self, dropped: Option<PathBuf>) {
        if self.picking {
            return;
        }
        self.picking = true;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let r = match dropped {
                Some(p) => Some(picture::load(&p)),
                None => picture::choose(),
            };
            let _ = tx.send(Msg::Picture(r.map(|r| r.map_err(|e| e.to_string()))));
            ctx.request_repaint();
        });
    }

    pub(crate) fn add_to_playlist(&mut self, id: String, name: String, uri: String) {
        let open = self.view == View::Playlist(id.clone());
        self.spawn(move |api| match api.add_to_playlist(&id, &[uri]) {
            Ok(()) if open => Msg::ContentChanged(format!("Añadida a «{name}»")),
            Ok(()) => Msg::Info(format!("Añadida a «{name}»")),
            Err(e) => Self::err(e),
        });
    }

    pub(crate) fn remove_from_playlist(&mut self, uri: String) {
        let Content::Tracks(TrackList { kind: ListKind::Playlist { id, .. }, tracks, .. }) = &mut self.content else {
            return;
        };
        let id = id.clone();
        tracks.retain(|t| t.uri != uri);
        self.spawn(move |api| match api.remove_from_playlist(&id, &uri) {
            Ok(()) => Msg::Info("Quitada de la playlist".into()),
            Err(e) => Msg::ContentChanged(e.to_string()),
        });
    }

    /// Mueve una canción dentro de la playlist abierta (arrastrar y soltar).
    pub(crate) fn move_track(&mut self, from: usize, to: usize) {
        let Content::Tracks(TrackList { kind: ListKind::Playlist { id, .. }, tracks, .. }) = &mut self.content else {
            return;
        };
        if from == to || from >= tracks.len() || to >= tracks.len() {
            return;
        }
        let id = id.clone();
        let t = tracks.remove(from);
        tracks.insert(to, t);
        let before = if to > from { to + 1 } else { to };
        self.spawn(move |api| match api.move_in_playlist(&id, from, before) {
            Ok(()) => Msg::Info(String::new()),
            Err(e) => Msg::ContentChanged(e.to_string()),
        });
    }

    // ── Cola y dispositivos ──

    pub(crate) fn toggle_queue_panel(&mut self) {
        self.show_queue = !self.show_queue;
        if self.show_queue {
            self.refresh_queue();
        }
    }

    fn refresh_queue(&self) {
        match &self.soloist {
            Some(s) if self.soloist_in_control() => s.send(SoloistCommand::GetQueue),
            _ => self.spawn(|api| match api.play_queue() {
                Ok(q) => Msg::Queue(q),
                Err(_) => Msg::Info(String::new()),
            }),
        }
    }

    pub(crate) fn load_devices(&mut self) {
        self.devices = None;
        self.spawn(|api| match api.devices() {
            Ok(d) => Msg::Devices(d),
            Err(e) => Self::err(e),
        });
    }

    pub(crate) fn transfer(&mut self, id: String, name: String) {
        let play = self.now.playing;
        self.last_poll = Instant::now();
        self.spawn(move |api| match api.transfer(&id, play) {
            Ok(()) => Msg::Info(format!("Sonando en {name}")),
            Err(e) => Self::err(e),
        });
    }

    pub(crate) fn transfer_to_soloist(&mut self) {
        let name = self.config.device_name.clone();
        let play = self.now.playing;
        self.spawn(move |api| match api.find_device(&name) {
            Ok(Some(id)) => match api.transfer(&id, play) {
                Ok(()) => Msg::Info("Sonando en este PC".into()),
                Err(e) => Self::err(e),
            },
            Ok(None) => Msg::Error("El reproductor de este PC aún no aparece en Spotify. Espera unos segundos.".into()),
            Err(e) => Self::err(e),
        });
    }

    // ── Bucle por frame ──

    fn process_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::LoggedIn(api, user) => {
                    self.login_pending = false;
                    self.session_expired = false;
                    self.profile_pending = false;
                    self.api = Some(api);
                    self.user = Some(user);
                    if self.setup.is_some() {
                        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                    self.home_cache = None;
                    if matches!(self.content, Content::Failed(_)) {
                        self.content = Content::None;
                    }
                    self.load_library();
                    self.load_view();
                }
                Msg::LoginFailed(e) => {
                    self.login_pending = false;
                    if e != auth::CANCELLED {
                        self.notify(e, true);
                    }
                }
                Msg::ProfileFailed(e) => {
                    // Sin conexión no se pierde la sesión: `tick` lo reintenta.
                    self.profile_pending = false;
                    self.last_profile = Instant::now();
                    if e.starts_with(auth::EXPIRED) {
                        self.handle_error(e);
                    } else if self.api.is_some() && self.user.is_none() {
                        let e = friendly(&e);
                        if matches!(self.content, Content::None) && !self.loading {
                            self.content = Content::Failed(e.clone());
                        }
                        self.library_error = Some(e);
                    }
                }
                Msg::Library(l) if self.api.is_some() => self.set_library(l),
                Msg::Library(_) => {}
                Msg::LibraryFailed(e) => {
                    if e.starts_with(auth::EXPIRED) {
                        self.handle_error(e);
                    } else if self.library_loaded {
                        self.notify(friendly(&e), true);
                    } else if self.api.is_some() {
                        self.library_error = Some(friendly(&e));
                    }
                }
                Msg::Content(seq, c) if self.is_current(seq) => {
                    match &c {
                        Content::Tracks(l) => {
                            crate::views::need_fonts(&self.ctx, &l.title);
                            l.tracks.iter().for_each(|t| self.fonts_for(t));
                            self.loading = matches!(self.view, View::Liked | View::Playlist(_) | View::Show(_));
                        }
                        Content::Home { recent, top_tracks, .. } => {
                            recent.iter().chain(top_tracks).for_each(|t| self.fonts_for(t));
                            self.home_cache = Some((Instant::now(), c.clone()));
                            self.loading = false;
                        }
                        Content::Profile { top_tracks, top_artists } => {
                            top_tracks.iter().for_each(|t| self.fonts_for(t));
                            top_artists.iter().for_each(|a| crate::views::need_fonts(&self.ctx, &a.name));
                            self.loading = false;
                        }
                        Content::Artist { artist, .. } => {
                            crate::views::need_fonts(&self.ctx, &artist.name);
                            self.loading = false;
                        }
                        _ => self.loading = false,
                    }
                    self.visible_key.0 = u64::MAX;
                    self.content = c;
                }
                Msg::Append(seq, mut t) if self.is_current(seq) => {
                    t.iter().for_each(|t| self.fonts_for(t));
                    if self.view == View::Liked {
                        self.saved.extend(t.iter().map(|t| (t.uri.clone(), true)));
                    }
                    if let Content::Tracks(l) = &mut self.content {
                        l.tracks.append(&mut t);
                    }
                }
                Msg::Loaded(seq) if self.is_current(seq) => self.loading = false,
                Msg::LoadFailed(seq, e) if self.is_current(seq) => {
                    self.loading = false;
                    if e.starts_with(auth::EXPIRED) {
                        self.handle_error(e);
                        continue;
                    }
                    let e = friendly(&e);
                    let empty = match &self.content {
                        Content::Tracks(l) => l.tracks.is_empty(),
                        c => matches!(c, Content::None),
                    };
                    if self.view == View::Search && self.search.is_none() {
                        self.search_done.0.clear();
                        self.search_error = Some(e);
                    } else if self.view != View::Search && empty {
                        self.content = Content::Failed(e);
                    } else {
                        // Ya hay algo en pantalla: se conserva y solo se avisa.
                        self.notify(e, true);
                    }
                }
                Msg::Search { seq, results, append } if self.is_current(seq) => {
                    self.set_search(results, append);
                    self.loading = false;
                }
                // Respuestas de una pantalla que ya no se está viendo.
                Msg::Content(..) | Msg::Append(..) | Msg::Loaded(_) | Msg::LoadFailed(..) | Msg::Search { .. } => {}
                Msg::Playback(state) => {
                    self.poll_pending = false;
                    self.apply_playback(state);
                }
                Msg::PlaybackFailed(e) => {
                    // El sondeo se repite solo: un fallo suelto no merece un aviso.
                    self.poll_pending = false;
                    if e.starts_with(auth::EXPIRED) {
                        self.handle_error(e);
                    }
                }
                Msg::Saved(list) => self.saved.extend(list),
                Msg::SavedFailed(uris) => uris.iter().for_each(|u| {
                    self.asked_saved.remove(u);
                }),
                Msg::PlayFallback(uri, err) => {
                    if err.starts_with(auth::EXPIRED) {
                        self.handle_error(err);
                    } else if let (Some(s), true, false) = (&self.soloist, self.soloist_ready(), uri.contains(":collection")) {
                        s.send(SoloistCommand::Activate);
                        s.send(SoloistCommand::Play(Some(uri)));
                    } else if err.contains("404") {
                        self.notify("El reproductor de este PC no está listo. Míralo en Ajustes.", true);
                    } else {
                        self.notify(err, true);
                    }
                }
                Msg::Devices(d) => self.devices = Some(d),
                Msg::Queue(q) => {
                    if !self.soloist_in_control() {
                        self.previous.clear();
                        self.set_queue(q.iter().map(track_entity).collect());
                    }
                }
                Msg::PlaylistCreated(p, image_error) => {
                    self.load_library();
                    self.navigate(View::Playlist(p.id));
                    match image_error {
                        None => self.notify(format!("Playlist «{}» creada", p.name), false),
                        Some(e) => self.notify(format!("Playlist creada, pero sin imagen: {e}"), true),
                    }
                }
                Msg::LibraryChanged(text) => {
                    self.load_library();
                    self.notify(text, false);
                }
                Msg::ContentChanged(text) => {
                    self.load_library();
                    if matches!(self.view, View::Playlist(_)) {
                        self.load_view();
                    }
                    let failed = text.starts_with("HTTP") || text.starts_with("Error");
                    self.notify(text, failed);
                }
                Msg::Dj(r) if self.api.is_some() => self.set_dj(r),
                Msg::Dj(_) => {}
                Msg::Picture(r) => {
                    self.picking = false;
                    match (r, &mut self.dialog) {
                        (Some(Ok(p)), Some(Dialog::Playlist(f))) => {
                            let tex = self.ctx.load_texture("portada", p.preview, egui::TextureOptions::LINEAR);
                            f.picture = Some((p.jpeg, tex));
                        }
                        (Some(Err(e)), _) => self.notify(e, true),
                        _ => {}
                    }
                }
                Msg::SoloistDownloaded(r) => self.finish_update(r),
                Msg::InstallerReady(r) => self.finish_app_update(r),
                Msg::Release(r, asked) => {
                    self.checking = false;
                    match r {
                        Ok(Some(r)) => {
                            // No se repite el aviso de una versión que ya se dejó para más tarde.
                            let known = matches!(&self.update, Update::Available(old) | Update::Failed(old, _) if *old == r);
                            if !known {
                                self.update = Update::Available(r);
                            }
                            self.show_update |= asked || !known;
                        }
                        Ok(None) if asked => self.notify("Ya tienes la última versión", false),
                        Err(_) if asked => self.notify("No se pudo comprobar. Revisa tu conexión a internet.", true),
                        _ => {}
                    }
                }
                Msg::Error(e) => self.handle_error(e),
                Msg::Info(text) => {
                    if !text.is_empty() {
                        self.notify(text, false);
                    }
                }
            }
        }
        while let Some(e) = self.sol_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.handle_soloist(e);
        }
        let keys = self.media.as_ref().map(|m| m.poll()).unwrap_or_default();
        let clicks = self.taskbar.as_ref().map(|t| t.poll()).unwrap_or_default();
        for k in keys.into_iter().chain(clicks) {
            self.media_key(k);
        }
    }

    fn apply_playback(&mut self, state: Option<api::PlaybackState>) {
        // Si Soloist manda, sus eventos tienen prioridad sobre el sondeo.
        if self.soloist_in_control() {
            return;
        }
        let Some(s) = state else {
            self.now.set_playing(false);
            self.now.device.clear();
            return;
        };
        if let Some(t) = s.item {
            let changed = self.now.uri != t.uri;
            if changed && self.sleep == Some(Sleep::EndOfTrack) && !self.now.uri.is_empty() {
                self.sleep = None;
                self.spawn(|api| match api.pause() {
                    Ok(()) => Msg::Info("Temporizador: música en pausa".into()),
                    Err(e) => Self::err(e),
                });
            }
            self.fonts_for(&t);
            self.now.cover = t.cover(64);
            self.now.cover_large = t.cover(300);
            self.now.artists = api::artist_names(&t.artists);
            self.now.artist_links = t.artists.into_iter().map(|a| (a.name, a.uri)).collect();
            self.now.duration_ms = t.duration_ms;
            self.now.uri = t.uri;
            self.now.title = t.name;
            if let Some(album) = t.album {
                self.now.album = album.name;
                self.now.album_uri = album.uri;
            }
            if changed && self.show_queue {
                self.refresh_queue();
            }
        }
        let context = s.context.map(|c| c.uri).unwrap_or_default();
        if context != self.now.context_uri {
            self.now.context_name.clear();
            self.now.context_uri = context;
        }
        self.now.playing = s.is_playing;
        self.now.set_position(s.progress_ms.unwrap_or(0));
        self.now.shuffle = s.shuffle_state;
        self.now.repeat = Repeat::from_str(&s.repeat_state);
        self.now.quality.clear();
        if let Some(d) = s.device {
            if self.volume_drag.is_none() && !lock(&self.volume_out).busy {
                self.now.volume = d.volume_percent.unwrap_or(self.now.volume);
            }
            self.now.device = d.name;
        }
    }

    /// Pregunta a Spotify qué canciones visibles están en la biblioteca (de 40 en 40).
    fn ask_saved(&mut self) {
        if self.api.is_none() || self.last_saved_ask.elapsed() < Duration::from_millis(400) {
            return;
        }
        if !self.now.uri.is_empty() {
            self.want_saved.borrow_mut().insert(self.now.uri.clone());
        }
        let batch: Vec<String> = self
            .want_saved
            .borrow_mut()
            .drain()
            .filter(|u| !self.saved.contains_key(u) && !self.asked_saved.contains(u) && !u.starts_with("spotify:local:"))
            .take(40)
            .collect();
        if batch.is_empty() {
            return;
        }
        self.last_saved_ask = Instant::now();
        self.asked_saved.extend(batch.iter().cloned());
        self.spawn(move |api| match api.are_saved(&batch) {
            Ok(v) => Msg::Saved(batch.into_iter().zip(v).collect()),
            Err(_) => Msg::SavedFailed(batch),
        });
    }

    fn tick(&mut self) {
        // Sondeo de la Web API solo cuando NO controlamos vía Soloist (modo mando).
        if self.user.is_some() && !self.soloist_in_control() && !self.poll_pending {
            let interval = if self.now.playing { 3 } else { 8 };
            if self.last_poll.elapsed() >= Duration::from_secs(interval) {
                self.last_poll = Instant::now();
                self.poll_pending = true;
                self.spawn(|api| match api.playback() {
                    Ok(s) => Msg::Playback(s),
                    Err(e) => Msg::PlaybackFailed(e.to_string()),
                });
            }
        }
        // Sesión guardada pero sin red al arrancar: seguimos intentándolo.
        if self.api.is_some() && self.user.is_none() && !self.profile_pending && self.last_profile.elapsed() > Duration::from_secs(15) {
            self.load_profile();
        }
        self.follow_dj();
        self.ask_saved();
        if self.config.stats {
            self.stats.tick(self.now.playing, Instant::now(), stats::local_now());
        }
        if self.search_typed.is_some_and(|t| t.elapsed() >= Duration::from_millis(380)) {
            self.run_search();
        }

        // ¿Se cerró el proceso de Soloist? El código 10 significa que la versión caducó.
        if let Some(code) = self.soloist.as_mut().and_then(|s| s.exit_code()) {
            let refused = self.soloist.as_ref().is_some_and(|s| s.exclusive_failed(code));
            self.soloist = None;
            if refused {
                self.config.exclusive = false;
                self.config.save();
                self.start_soloist();
                self.notify("Tu salida de audio no permite el modo exclusivo. Lo hemos apagado.", true);
                return;
            }
            self.sol = SoloistStatus { message: format!("El reproductor se cerró (código {code})"), ..Default::default() };
            if code == 10 {
                self.sol.days_left = Some(0);
                self.sol.message = "Esta versión del reproductor ha caducado".into();
            }
        }
        // Versiones nuevas: al abrir (terminada la guía) y luego dos veces al día.
        let due = self.last_check.is_none_or(|t| t.elapsed() > Duration::from_secs(12 * 3600));
        if due && self.config.check_updates && self.setup.is_none() {
            self.check_updates(false);
        }
        // Renovación automática antes de que caduque, sin cortar la música.
        let days = self.sol.days_left.unwrap_or(u32::MAX);
        let retry_ok = self.update_failed_at.is_none_or(|t| t.elapsed() > Duration::from_secs(3600));
        if self.config.auto_update_soloist && days <= 14 && retry_ok && !self.updating && !self.now.playing {
            self.update_soloist();
        }

        if let Some(Sleep::At(t)) = self.sleep {
            if Instant::now() >= t {
                self.sleep = None;
                if self.now.playing {
                    self.control(Ctl::TogglePlay);
                }
                self.notify("Temporizador: música en pausa", false);
            }
        }
        if let Some(m) = &mut self.media {
            m.update(&self.now);
        }
        if let Some(t) = &mut self.taskbar {
            t.update(self.now.playing);
        }
        if self.toast.as_ref().is_some_and(|t| t.2.elapsed() > Duration::from_secs(5)) {
            self.toast = None;
        }
    }

    pub(crate) fn save_settings(&mut self) {
        let restart = self.draft.soloist_path != self.config.soloist_path
            || self.draft.soloist_api_key != self.config.soloist_api_key
            || self.draft.device_name != self.config.device_name
            || self.draft.normalization != self.config.normalization;
        // Solo lo que se edita en borrador; el resto de ajustes se guarda al cambiarlo.
        let d = self.draft.clone();
        self.config.soloist_path = d.soloist_path;
        self.config.soloist_api_key = d.soloist_api_key;
        self.config.device_name = d.device_name;
        self.config.normalization = d.normalization;
        self.config.client_id = d.client_id;
        self.config.save();
        self.notify("Ajustes guardados", false);
        if restart {
            if let Ok(mut d) = self.sol_device.lock() {
                *d = None;
            }
            self.start_soloist();
        }
    }
}

/// En minúsculas y sin tildes, para que «cod» encuentre «Código».
pub(crate) fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

/// Filtra y ordena una lista; devuelve los índices originales.
fn arrange(tracks: &[Track], filter: &str, sort: Sort, desc: bool) -> Vec<usize> {
    let f = fold(filter.trim());
    let album = |t: &Track| t.album.as_ref().map(|a| fold(&a.name)).unwrap_or_default();
    let mut v: Vec<usize> = (0..tracks.len())
        .filter(|&i| {
            let t = &tracks[i];
            f.is_empty()
                || fold(&t.name).contains(&f)
                || t.artists.iter().any(|a| fold(&a.name).contains(&f))
                || album(t).contains(&f)
        })
        .collect();
    match sort {
        Sort::Default => {}
        Sort::Title => v.sort_by_cached_key(|&i| fold(&tracks[i].name)),
        Sort::Artist => v.sort_by_cached_key(|&i| fold(&api::artist_names(&tracks[i].artists))),
        Sort::Album => v.sort_by_cached_key(|&i| album(&tracks[i])),
        Sort::Duration => v.sort_by_key(|&i| tracks[i].duration_ms),
    }
    if desc {
        v.reverse();
    }
    v
}

/// Las descripciones de playlists traen HTML (enlaces y entidades).
/// Explica un fallo de carga sin tecnicismos.
fn friendly(e: &str) -> String {
    if e.contains("client scope") {
        "Esta pantalla necesita un permiso nuevo. Pulsa «Renovar acceso» arriba.".into()
    } else if e.starts_with("Error de red") {
        "No hay respuesta de Spotify. Comprueba tu conexión a internet y vuelve a intentarlo.".into()
    } else if e.starts_with("HTTP 5") {
        "Spotify tiene problemas ahora mismo. Prueba en un rato.".into()
    } else if e.starts_with("HTTP 404") {
        "Esto ya no está disponible en Spotify.".into()
    } else {
        e.to_owned()
    }
}

fn plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    for (a, b) in [("&quot;", "\""), ("&#x27;", "'"), ("&#39;", "'"), ("&#x2F;", "/"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")] {
        out = out.replace(a, b);
    }
    out
}

impl eframe::App for MicroMusicApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stats.finish();
    }

    #[cfg(feature = "pruebas")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::remote::hook(ctx, raw);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_messages();
        self.tick();
        crate::views::draw(self, ctx);
        crate::emoji::paint(ctx);
        crate::covers::sweep(ctx);

        // En reposo solo repintamos para el sondeo, así la app casi no consume CPU.
        let next = if self.now.playing { 500 } else { 1500 };
        ctx.request_repaint_after(Duration::from_millis(next));
    }
}

fn lock(m: &Mutex<VolumeOut>) -> std::sync::MutexGuard<'_, VolumeOut> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(name: &str, artist: &str, ms: u64) -> Track {
        Track {
            name: name.into(),
            artists: vec![api::ArtistRef { name: artist.into(), uri: String::new() }],
            duration_ms: ms,
            ..Default::default()
        }
    }

    #[test]
    fn filters_and_sorts() {
        let l = [t("Necio", "Romeo", 3), t("besame", "Isaac", 1), t("Hilito", "Romeo", 2)];
        assert_eq!(arrange(&l, "", Sort::Default, false), [0, 1, 2]);
        assert_eq!(arrange(&l, "ROMEO", Sort::Default, false), [0, 2]);
        assert_eq!(arrange(&l, "", Sort::Title, false), [1, 2, 0]);
        assert_eq!(arrange(&l, "", Sort::Duration, true), [0, 2, 1]);
        let l = [t("Última guagua", "Juan Peña", 1), t("Zeta", "Ana", 2)];
        assert_eq!(arrange(&l, "ultima", Sort::Default, false), [0]);
        assert_eq!(arrange(&l, "Úl", Sort::Default, false), [0]);
        assert_eq!(arrange(&l, "pena", Sort::Default, false), [0]);
        assert_eq!(arrange(&l, "", Sort::Title, false), [0, 1]);
    }

    #[test]
    fn dj_knows_its_block() {
        let b = |uris: &[&str]| Block { tracks: uris.iter().map(|u| Track { uri: (*u).into(), ..Default::default() }).collect(), ..Default::default() };
        let mut dj = Dj { blocks: vec![b(&["a", "b"]), b(&["c", "a"])], ..Default::default() };
        assert_eq!([0, 1, 2, 3].map(|i| dj.block_of(i)), [Some((0, 2)), Some((0, 2)), Some((1, 4)), Some((1, 4))]);
        assert_eq!(dj.block_of(4), None);
        assert_eq!(dj.find("a"), Some(0));
        dj.at = Some(1);
        assert_eq!((dj.find("a"), dj.find("b"), dj.find("z")), (Some(3), Some(1), None));
    }

    #[test]
    fn view_from_uri() {
        assert_eq!(View::from_uri("spotify:album:abc"), Some(View::Album("abc".into())));
        assert_eq!(View::from_uri("spotify:track:abc"), None);
        assert_eq!(View::from_uri(""), None);
    }

    #[test]
    fn cleans_descriptions() {
        assert_eq!(plain_text("A &amp; <a href=\"x\">B</a>"), "A & B");
    }
}
