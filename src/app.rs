//! Estado de la aplicación y lógica (sin dibujo; el dibujo está en `views.rs`).
//!
//! Modelo de hilos:
//! - El hilo principal dibuja la interfaz con egui (solo repinta cuando algo cambia).
//! - Cada petición a la Web API se ejecuta en un hilo corto (`spawn`) que manda `Msg` por
//!   un canal; la interfaz los procesa al principio de cada frame.
//! - Soloist tiene su propio hilo WebSocket que envía `SoloistEvent` por otro canal. Con
//!   YouTube Music ocupa su lugar `youtube::engine`, que habla igual.

use crate::api::{self, AlbumRef, Api, Artist, Device, Match, Playlist, SearchResults, Show, Track, User};
use crate::auth;
use crate::config::{move_to_folder, Config, Folder, Service, Tokens};
use crate::dj::{self, Block};
use crate::fusion::{owner, pair};
use crate::jam::{Have, Jam, Mine, News, Song, Step, MAX_LIST};
use crate::media::{Media, MediaKey};
use crate::taskbar::Taskbar;
use crate::picture::{self, Picture};
use crate::release::Release;
use crate::audio::Audio;
use crate::soloist::{self, Entity, Soloist, SoloistCommand, SoloistEvent};
use crate::setup::Setup;
use crate::stats::{self, Span, Stats};
use crate::updater;
use crate::youtube::{self, catalog::Catalog, engine::Engine};
use serde_json::json;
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
    /// Pantalla que corresponde a una URI ("spotify:album:…", "youtube:album:…").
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
    Home { recent: Vec<Track>, top_tracks: Vec<Track>, top_artists: Vec<Artist>, mixes: Vec<Playlist> },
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
    /// Dónde se crea, si hay dos servicios.
    pub on: Service,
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
    /// Una canción que no se encontró con seguridad en el servicio de la playlist.
    Choose(Doubt),
    /// Crear un Jam o entrar en uno: apodo y código.
    /// `invited`: llega de un enlace.
    Jam { name: String, code: String, invited: bool },
    /// Lo nuevo, después de actualizar.
    News(Vec<&'static crate::news::New>),
}

/// La canción que se quería añadir y las del otro servicio que se le parecen.
pub struct Doubt {
    /// Playlist (id y nombre) a la que va.
    pub id: String,
    pub name: String,
    pub song: String,
    pub options: Vec<Track>,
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
    /// Con los dos servicios, la segunda cuenta va al final (falta si no respondió).
    LoggedIn(Arc<Api>, User, Option<User>),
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
    Doubt(Doubt),
    /// Canciones para el Jam; `true` = ponerlas ya.
    JamSongs(Vec<Song>, bool),
    /// La versión de una canción del Jam en esta cuenta.
    JamMine(String, Mine),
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
    /// Debería sonar, pero espera a la red: la barra no avanza.
    stalled: bool,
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
            stalled: false,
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
        let p = if self.playing && !self.stalled {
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
    /// La lista entera, si se tiene: para la cola propia. `uris` empieza en la elegida.
    pub full: Vec<Track>,
    /// Lo pone el Jam.
    pub(crate) jam: bool,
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
    /// La cuenta de YouTube Music, con los dos servicios juntos.
    pub(crate) tube_user: Option<User>,
    /// Servicios con la sesión guardada (Spotify, YouTube Music).
    links: [bool; 2],
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    sol_rx: Option<Receiver<SoloistEvent>>,
    /// Con los dos servicios juntos, lo que cuenta Soloist de sí mismo (`sol_rx` es la cola común).
    side_rx: Option<Receiver<SoloistEvent>>,
    /// Antes que `soloist`: al cerrar debe devolverle su volumen mientras aún existe.
    pub(crate) audio: Audio,
    pub(crate) soloist: Option<Soloist>,
    /// El reproductor de YouTube Music, en lugar de Soloist.
    tube: Option<Engine>,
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
    /// Los de YouTube Music, con los dos servicios juntos.
    tube_stats: Option<Stats>,
    last_trouble: Option<Instant>,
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
    /// En cuál se está entrando.
    pub(crate) login_of: Service,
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
    pub(crate) jam: Option<Jam>,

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
        let (stats, tube_stats) = load_stats(&config);
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            setup: (!config.setup_done).then(|| if config.setup_step == 0 { Setup::first() } else { Setup::at(config.setup_step) }),
            draft: config.clone(),
            config,
            api: None,
            user: None,
            tube_user: None,
            links: [false; 2],
            tx,
            rx,
            sol_rx: None,
            side_rx: None,
            audio: Audio::new(),
            soloist: None,
            tube: None,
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
            stats,
            tube_stats,
            last_trouble: None,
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
            login_of: Service::Spotify,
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
            jam: None,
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
        app.open_session();
        if app.config.setup_step > 0 && !app.youtube() {
            crate::setup::ensure_player(&mut app);
        }
        app
    }

    /// Sesión guardada de una ejecución anterior, y el reproductor de su servicio.
    fn open_session(&mut self) {
        let catalog = youtube::session::Session::load().map(|s| Arc::new(Catalog::new(s)));
        let spotify = Tokens::load().filter(|_| !self.config.client_id.is_empty()).map(|t| Api::new(self.config.client_id.clone(), t));
        self.links = [spotify.is_some(), catalog.is_some()];
        if self.config.fused && self.links != [true; 2] {
            // Falta una de las dos cuentas: se sigue con la otra.
            self.config.split(if catalog.is_some() { Service::Youtube } else { Service::Spotify });
            self.config.save();
            (self.stats, self.tube_stats) = load_stats(&self.config);
        }
        self.api = match (spotify, catalog) {
            (Some(s), Some(c)) if self.config.fused => Some(Api::both(&s, c, self.config.preferred)),
            (_, Some(c)) if self.youtube() => Some(Api::youtube(c)),
            (Some(s), _) if !self.youtube() => Some(s),
            _ => None,
        }
        .map(Arc::new);
        if self.api.is_some() {
            self.start_tube();
            self.load_profile();
        }
        if self.youtube() {
            return;
        }
        // Si soloist.exe se movió, lo buscamos en vez de pedir la ruta.
        if let Some(path) = updater::locate(&self.config.soloist_path) {
            if path != self.config.soloist_path.trim() {
                self.config.soloist_path = path;
                self.config.save();
                self.draft = self.config.clone();
            }
        }
        if self.config.autostart_soloist {
            self.start_soloist();
        }
    }

    // ── Servicio ──

    /// ¿Hay solo YouTube Music? Con los dos juntos, no: está todo lo de Spotify.
    pub(crate) fn youtube(&self) -> bool {
        self.config.service == Service::Youtube && !self.config.fused
    }

    pub(crate) fn linked(&self, s: Service) -> bool {
        self.links[s as usize]
    }

    /// Junta los dos servicios, o los separa.
    pub(crate) fn set_fused(&mut self, on: bool) {
        if on != self.config.fused && (!on || self.links == [true; 2]) {
            self.change(|c| if on { c.fuse() } else { c.split(c.service) });
        }
    }

    pub(crate) fn set_preferred(&mut self, to: Service) {
        self.config.preferred = to;
        self.config.save();
        self.api = self.api.take().map(|a| Arc::new(a.preferring(to)));
        self.home_cache = None;
    }

    /// Entra en el otro servicio sin dejar el que se usa.
    pub(crate) fn link(&mut self, of: Service) {
        if of == Service::Spotify && self.config.client_id.trim().is_empty() {
            // Spotify pide sus códigos: para eso está la guía.
            self.set_service(of);
            self.setup = Some(Setup::at(1));
            return;
        }
        self.login_to(of);
    }

    /// Cierra la sesión de uno de los dos y sigue con el otro.
    pub(crate) fn unlink(&mut self, of: Service) {
        if !self.config.fused && of == self.config.service {
            return self.logout();
        }
        match (&mut self.tube_stats, of) {
            (Some(s), Service::Youtube) => s.clear(),
            (Some(_), Service::Spotify) => self.stats.clear(),
            _ => Stats::load(of).clear(),
        }
        *self.permit(of) = false;
        self.drop_service(of);
        self.notify(format!("Sesión de {} cerrada", of.name()), false);
    }

    fn drop_service(&mut self, of: Service) {
        forget_session(of);
        if self.config.fused {
            self.change(|c| c.split(of.other()));
        } else {
            self.links[of as usize] = false;
            self.config.save();
        }
    }

    /// Pasa al otro servicio. Cada uno conserva su sesión y sus carpetas.
    pub(crate) fn set_service(&mut self, to: Service) {
        if self.config.service != to && !self.config.fused {
            self.change(|c| {
                c.service = to;
                std::mem::swap(&mut c.folders, &mut c.parked_folders);
            });
        }
    }

    /// Cierra todo, cambia de servicio y vuelve a abrir.
    fn change(&mut self, to: impl FnOnce(&mut Config)) {
        self.leave_jam();
        self.cancel_login();
        self.login_pending = false;
        self.stop_soloist();
        self.close_session();
        self.sol = SoloistStatus::default();
        self.session_expired = false;
        self.now = NowPlaying { volume: self.config.youtube_volume, ..Default::default() };
        self.queue.clear();
        self.previous.clear();
        self.devices = None;
        self.sleep = None;
        self.show_now = false;
        self.history.clear();
        self.forward.clear();
        self.lib_filter = LibFilter::All;
        self.search_tab = SearchTab::All;
        self.search_query.clear();
        self.finish_stats();
        self.tab = Default::default();
        to(&mut self.config);
        self.config.save();
        (self.stats, self.tube_stats) = load_stats(&self.config);
        self.draft = self.config.clone();
        self.open_session();
        self.load_view();
    }

    pub(crate) fn cancel_login(&mut self) {
        if !std::mem::take(&mut self.login_pending) {
            return;
        }
        if self.login_of == Service::Youtube {
            // Lo confirma el mensaje que llega cuando la ventana se ha cerrado del todo.
            self.login_pending = true;
            youtube::login::cancel();
        } else {
            auth::cancel_login();
        }
    }

    /// ¿Se cuentan los minutos? Cada servicio tiene su permiso.
    pub(crate) fn counting(&self) -> bool {
        let c = &self.config;
        if c.fused { c.stats || c.youtube_stats } else if self.youtube() { c.youtube_stats } else { c.stats }
    }

    pub(crate) fn set_counting(&mut self, on: bool) {
        if self.config.fused {
            *self.permit(Service::Spotify) = on;
            *self.permit(Service::Youtube) = on;
        } else {
            *self.permit(self.config.service) = on;
        }
        self.config.save();
    }

    fn permit(&mut self, of: Service) -> &mut bool {
        match of {
            Service::Spotify => &mut self.config.stats,
            Service::Youtube => &mut self.config.youtube_stats,
        }
    }

    /// Lo escuchado, sumando los dos servicios si están juntos.
    pub(crate) fn listened(&self) -> Stats {
        self.stats.sum(self.tube_stats.as_ref())
    }

    fn count(&mut self) {
        let (now, clock, playing) = (Instant::now(), stats::local_now(), self.now.playing);
        let of = owner(&self.now.uri);
        match &mut self.tube_stats {
            Some(tube) => {
                self.stats.tick(playing && of == Service::Spotify && self.config.stats, now, clock);
                tube.tick(playing && of == Service::Youtube && self.config.youtube_stats, now, clock);
            }
            None => self.stats.tick(playing, now, clock),
        }
    }

    fn finish_stats(&mut self) {
        self.stats.finish();
        if let Some(s) = &mut self.tube_stats {
            s.finish();
        }
    }

    fn start_tube(&mut self) {
        self.tube = None;
        let Some(api) = self.api.clone() else { return };
        let Some(catalog) = api.catalog().cloned() else { return };
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        self.sol_rx = Some(rx);
        self.sol = SoloistStatus::default();
        self.tube = Some(Engine::start(&api, catalog, self.audio.direct(), self.config.youtube_volume, self.config.youtube_even, tx, move || ctx.request_repaint()));
        self.apply_cross();
        self.apply_eq();
    }

    /// En un Jam cada canción tiene que durar lo mismo para todos: ahí no se mezclan.
    pub(crate) fn apply_cross(&self) {
        if let Some(t) = &self.tube {
            t.set_cross(if self.jam.is_some() { 0 } else { self.config.crossfade });
        }
    }

    pub(crate) fn set_even(&mut self, on: bool) {
        self.config.youtube_even = on;
        self.config.save();
        if let Some(t) = &self.tube {
            t.set_even(on);
        }
    }

    /// Manda una orden al reproductor de este PC, sea cual sea.
    fn order(&self, c: SoloistCommand) {
        match (&self.tube, &self.soloist) {
            (Some(t), _) => t.send(c),
            (_, Some(s)) => s.send(c),
            _ => {}
        }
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

    /// ¿Mandamos los controles al reproductor de este PC (rápido, local) o a la Web API (mando a distancia)?
    pub(crate) fn soloist_in_control(&self) -> bool {
        self.soloist_ready() && self.sol.is_active
    }

    fn soloist_ready(&self) -> bool {
        // La cola común siempre está; de Soloist ya se ocupa ella.
        (self.config.fused && self.tube.is_some()) || (self.soloist.is_some() || self.tube.is_some()) && self.sol.connected && self.sol.logged_in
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

    /// Tus cuentas: una, o dos con los servicios juntos.
    fn my_ids(&self) -> Vec<String> {
        self.user.iter().chain(&self.tube_user).map(|u| u.id.clone()).filter(|id| !id.is_empty()).collect()
    }

    // ── Sesión ──

    fn load_profile(&mut self) {
        let Some(api) = self.api.clone() else { return };
        self.last_profile = Instant::now();
        self.profile_pending = true;
        // Con dos, una sola también vale: la otra ya llegará.
        let fused = api.is_fused();
        self.spawn(move |a| {
            if !fused {
                return match a.patient(|| true).me() {
                    Ok(user) => Msg::LoggedIn(api, user, None),
                    Err(e) => Msg::ProfileFailed(e.to_string()),
                };
            }
            let (s, y) = (a.half(Service::Spotify), a.half(Service::Youtube));
            let (s, y) = std::thread::scope(|t| {
                let y = t.spawn(|| y.me());
                (s.me(), y.join().unwrap_or_else(|_| Err(anyhow::anyhow!("hilo interrumpido"))))
            });
            match (s, y) {
                (Err(e), _) | (_, Err(e)) if is_expired(&e.to_string()) => Msg::ProfileFailed(e.to_string()),
                (Ok(s), y) => Msg::LoggedIn(api, s, y.ok()),
                (Err(_), Ok(y)) => Msg::LoggedIn(api, y, None),
                (Err(e), Err(_)) => Msg::ProfileFailed(e.to_string()),
            }
        });
    }

    pub(crate) fn login(&mut self) {
        self.login_to(if self.config.fused { Service::Spotify } else { self.config.service });
    }

    fn login_to(&mut self, of: Service) {
        if self.login_pending {
            return;
        }
        self.login_of = of;
        if of == Service::Youtube {
            return self.login_google();
        }
        if self.config.client_id.trim().is_empty() {
            self.notify("Primero escribe tu Client ID en Ajustes", true);
            self.navigate(View::Settings);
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
                        Ok(user) => Msg::LoggedIn(api, user, None),
                        Err(e) => Msg::LoginFailed(e.to_string()),
                    }
                }
                Err(e) => Msg::LoginFailed(e.to_string()),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    /// Abre la ventana de Google y espera a que se entre en ella.
    fn login_google(&mut self) {
        if std::mem::replace(&mut self.login_pending, true) {
            return;
        }
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let enter = || {
                let Some(s) = youtube::login::ask()? else { return Ok(None) };
                let api = Arc::new(Api::youtube(Arc::new(Catalog::new(s.clone()))));
                let user = api.me()?;
                s.save()?;
                anyhow::Ok(Some((api, user)))
            };
            let _ = tx.send(match enter() {
                Ok(Some((api, user))) => Msg::LoggedIn(api, user, None),
                Ok(None) => Msg::LoginFailed(auth::CANCELLED.into()),
                Err(e) => Msg::LoginFailed(e.to_string()),
            });
            ctx.request_repaint();
        });
    }

    pub(crate) fn logout(&mut self) {
        if self.config.fused {
            // La guía cambió el Client ID: se empieza de cero con Spotify.
            self.change(|c| c.split(Service::Spotify));
        }
        forget_session(self.config.service);
        self.links[self.config.service as usize] = false;
        self.clear_stats();
        self.close_session();
        self.notify("Sesión cerrada", false);
    }

    /// Borra lo apuntado y deja de contar.
    pub(crate) fn clear_stats(&mut self) {
        self.stats.clear();
        if let Some(s) = &mut self.tube_stats {
            s.clear();
        }
        if self.counting() {
            self.set_counting(false);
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
        self.tube = None;
        self.api = None;
        self.user = None;
        self.tube_user = None;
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
        if is_expired(&e) {
            let of = if e.starts_with(youtube::session::EXPIRED) { Service::Youtube } else { Service::Spotify };
            if self.config.fused && self.api.is_some() {
                self.drop_service(of);
                self.notify(format!("{} cerró tu sesión. Sigues con {}; vuelve a conectarlo en Ajustes.", of.name(), of.other().name()), true);
            } else if self.api.is_some() && of == self.config.service {
                forget_session(of);
                self.links[of as usize] = false;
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
        let me = self.my_ids();
        let mut items = Vec::new();
        for p in l.playlists {
            // De las tuyas interesa cuánto hay; de las demás, de quién son.
            let detail = match p.total() {
                Some(1) if me.contains(&p.owner.id) => "1 canción".to_owned(),
                Some(n) if me.contains(&p.owner.id) => format!("{n} canciones"),
                _ => p.owner.display_name.clone().unwrap_or(p.owner.id.clone()),
            };
            items.push(LibItem {
                filter: LibFilter::Playlists,
                subtitle: format!("Playlist · {detail}"),
                image: api::pick_image(&p.images, 64),
                editable_id: (me.contains(&p.owner.id) || p.collaborative).then(|| p.id.clone()),
                own: me.contains(&p.owner.id).then(|| p.public.unwrap_or(false)),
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
        self.drop_soloist("");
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
        match Soloist::start(
            self.config.soloist_path.trim(),
            self.config.soloist_api_key.trim(),
            &self.config.device_name,
            &self.config.normalization,
            // Si se quedara con la salida, YouTube Music no podría sonar.
            self.config.exclusive && !self.config.fused,
            tx,
            move || ctx.request_repaint(),
        ) {
            Ok(s) => {
                match &self.tube {
                    // Lo maneja la cola común; aquí solo interesa si está listo.
                    Some(t) if self.config.fused => {
                        let (side, side_rx) = channel();
                        self.side_rx = Some(side_rx);
                        let ctx = self.ctx.clone();
                        t.link(s.sender(), rx, move |e| {
                            let _ = side.send(e);
                            ctx.request_repaint();
                        });
                    }
                    _ => self.sol_rx = Some(rx),
                }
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
        self.drop_soloist("Detenido");
    }

    fn drop_soloist(&mut self, message: &str) {
        self.audio.detach();
        self.side_rx = None;
        if let Some(t) = self.tube.as_ref().filter(|_| self.config.fused) {
            t.unlink();
        }
        self.soloist = None;
        self.reset_sol(message.into());
    }

    fn reset_sol(&mut self, message: String) {
        // La cola común puede seguir sonando sin él.
        let is_active = self.sol.is_active && self.config.fused && self.tube.is_some();
        self.sol = SoloistStatus { message, is_active, ..Default::default() };
    }

    /// Lo que cuenta Soloist de sí mismo cuando la cola la lleva otro.
    fn hear_side(&mut self, e: SoloistEvent) {
        match e {
            SoloistEvent::Connected => {
                self.sol.connected = true;
                self.sol.message.clear();
                self.sol.days_left = soloist::days_left();
            }
            SoloistEvent::Stopped(reason) => {
                (self.sol.connected, self.sol.logged_in) = (false, false);
                self.sol.message = reason;
            }
            SoloistEvent::Auth { logged_in, .. } => self.sol.logged_in = logged_in,
            _ => {}
        }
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
            // Es la cola común: del estado de Soloist se ocupa `hear_side`.
            SoloistEvent::Connected | SoloistEvent::Stopped(_) if self.config.fused => {}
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
                if !self.config.fused {
                    self.sol.logged_in = logged_in;
                }
                self.sol.is_active = is_active;
                if is_active {
                    self.now.device = self.config.device_name.clone();
                    self.order(SoloistCommand::GetState);
                    self.order(SoloistCommand::GetQueue);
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
                    self.leave_jam();
                    self.order(SoloistCommand::Pause);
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
                self.now.stalled = s == "buffering";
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
        // «Canciones que te gustan» de YouTube Music, cuando es el único, es la de siempre.
        let view = if self.youtube() && view == View::Playlist("LM".into()) { View::Liked } else { view };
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
                    let (recent, top_tracks, top_artists, mixes) = std::thread::scope(|s| {
                        // En YouTube Music sería otra vez lo escuchado hace poco.
                        let t = s.spawn(|| if api.only_youtube() { Vec::new() } else { api.top_tracks("short_term").unwrap_or_default() });
                        let a = s.spawn(|| api.top_artists("short_term").unwrap_or_default());
                        let m = s.spawn(|| api.suggestions());
                        (api.recently_played(), t.join().unwrap_or_default(), a.join().unwrap_or_default(), m.join().unwrap_or_default())
                    });
                    match recent {
                        Ok(recent) => Msg::Content(seq, Content::Home { recent, top_tracks, top_artists, mixes }),
                        Err(e) => Msg::LoadFailed(seq, e.to_string()),
                    }
                })
            }
            View::Top => {
                let range = self.top_range;
                let title = if self.youtube() { "Historial" } else { "Lo que más escuchas" };
                self.spawn_view(seq, move |api| match api.top_tracks(range) {
                    Ok(tracks) => Msg::Content(
                        seq,
                        Content::Tracks(TrackList {
                            title: title.into(),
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
                    context_uri: Some(if self.youtube() { youtube::catalog::LIKED.into() } else { format!("spotify:user:{}:collection", self.user_id()) }),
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
            View::Playlist(id) if id == "LM" => {
                let list = TrackList {
                    title: "Canciones que te gustan".into(),
                    subtitle: Service::Youtube.name().into(),
                    context_uri: Some(youtube::catalog::LIKED.into()),
                    show_album: true,
                    ..Default::default()
                };
                self.stream_list(seq, list, |api, f| api.half(Service::Youtube).liked_tracks(f));
            }
            View::Playlist(id) => {
                let me = self.my_ids();
                let current = self.seq.clone();
                self.spawn_view_stream(seq, move |api, send| {
                    let meta = match api.playlist(&id) {
                        Ok(m) => m,
                        Err(e) => return send(Msg::LoadFailed(seq, e.to_string())),
                    };
                    let owner = meta.owner.display_name.clone().unwrap_or(meta.owner.id.clone());
                    let owned = me.contains(&meta.owner.id);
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
        // YouTube Music lleva su propia cuenta: con los dos, a Spotify solo le importa lo suyo.
        let fused = self.config.fused;
        let ours = |uri: &str| !fused || owner(uri) == Service::Spotify;
        fn count<T>(p: &Option<api::Paging<Option<T>>>, ours: impl Fn(&T) -> bool) -> usize {
            p.as_ref().map_or(0, |p| if p.items.is_empty() { 0 } else { p.items.iter().filter(|i| i.as_ref().is_none_or(&ours)).count().max(1) })
        }
        let n = self.search.as_ref().map_or(0, |r| match self.search_tab {
            SearchTab::All => 0,
            SearchTab::Tracks => r.tracks.as_ref().map_or(0, |p| {
                let n = p.items.iter().filter(|t| ours(&t.uri) || t.twin.as_deref().is_some_and(ours)).count();
                if p.items.is_empty() { 0 } else { n.max(1) }
            }),
            SearchTab::Artists => count(&r.artists, |a| ours(&a.uri)),
            SearchTab::Albums => count(&r.albums, |a| ours(&a.uri)),
            SearchTab::Playlists => count(&r.playlists, |a| ours(&a.uri)),
            SearchTab::Shows => count(&r.shows, |a| ours(&a.uri)),
            SearchTab::Episodes => count(&r.episodes, |a| ours(&a.uri)),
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
                if let Some(t) = old.tracks.as_mut().filter(|_| self.config.fused) {
                    t.items = pair(std::mem::take(&mut t.items), self.config.preferred);
                }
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
        if self.jam.is_some() && !req.jam {
            return self.jam_play(req);
        }
        self.dj.on = req.dj;
        if let Some(on) = req.shuffle {
            self.now.shuffle = on;
        }
        // Si está sonando en otro dispositivo, seguimos ahí; si no, suena en este PC.
        let stay = self.other_device_active() && self.now.playing;
        // Lo de YouTube Music solo puede sonar aquí.
        let elsewhere = stay && self.config.fused && req.context_uri.iter().chain(&req.uris).all(|u| owner(u) == Service::Spotify);
        if let Some(t) = self.tube.as_ref().filter(|_| !elsewhere) {
            let PlayReq { context_uri: context, mut uris, mut offset, position_ms, shuffle, full, jam: alone, .. } = req;
            let whole = !full.is_empty();
            if whole {
                // Una lista ordenada a mano empieza por la elegida.
                offset = offset.or_else(|| uris.first().filter(|_| context.is_none() && shuffle != Some(true)).cloned());
                uris = full.iter().map(|t| t.uri.clone()).collect();
            }
            return t.load(youtube::engine::Request { context, uris, offset, shuffle, position_ms, tracks: full, whole, alone });
        }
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
        if self.jam.is_some() {
            // Elegir una canción es ponerla a ella, no todas las que van detrás.
            return self.jam_play(PlayReq { full: vec![(*first).clone()], ..Default::default() });
        }
        let uris = tracks[pos..].iter().filter(|t| !t.is_local).take(MAX_URIS).map(|t| t.uri.clone()).collect();
        // Los episodios siguen por donde se dejaron.
        let position_ms = first
            .resume_point
            .as_ref()
            .filter(|r| first.is_episode() && !r.fully_played)
            .map_or(0, |r| r.resume_position_ms);
        // La cola común la lleva la app: mejor si ya sabe todo lo que viene.
        let full = if self.config.fused && !self.loading { tracks.iter().filter(|t| !t.is_local).map(|t| (*t).clone()).collect() } else { Vec::new() };
        self.play(PlayReq { offset: context.is_some().then(|| first.uri.clone()), context_uri: context, uris, position_ms, full, ..Default::default() });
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
        let full = if self.config.fused { self.dj.tracks().skip(from).take(MAX_URIS).cloned().collect() } else { Vec::new() };
        self.play(PlayReq { uris, shuffle: Some(false), dj: true, full, ..Default::default() });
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
            Err(e) if is_expired(&e) => self.handle_error(e),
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
            if self.soloist_in_control() {
                uris.into_iter().for_each(|u| self.order(SoloistCommand::AddToQueue(u)));
                self.order(SoloistCommand::GetQueue);
            } else {
                self.spawn(move |api| match uris.iter().try_for_each(|u| api.queue(u)) {
                    Ok(()) => Msg::Info(String::new()),
                    Err(e) => Self::err(e),
                });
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
        if self.jam.is_some() {
            return self.jam_find(move |api| api.songs(&[uri]), false);
        }
        // Soloist solo acepta canciones en su cola local; los episodios van por la Web API.
        // La cola común los acepta, y es la única que puede con YouTube Music.
        let mine = self.config.fused && (self.soloist_in_control() || owner(&uri) == Service::Youtube);
        if mine || (self.soloist_in_control() && api::is_song(&uri)) {
            self.order(SoloistCommand::AddToQueue(uri));
            self.order(SoloistCommand::GetQueue);
            self.notify("Añadida a la cola", false);
        } else {
            self.spawn(move |api| match api.queue(&uri) {
                Ok(()) => Msg::Info("Añadida a la cola".into()),
                Err(e) => Self::err(e),
            });
        }
    }

    // ── Jam ──

    pub(crate) fn enter_jam(&mut self, code: &str, name: &str) {
        self.config.nick = name.trim().to_owned();
        self.config.save();
        let ctx = self.ctx.clone();
        let on = if self.config.fused { vec![Service::Spotify, Service::Youtube] } else { vec![self.config.service] };
        self.jam = Some(Jam::enter(code, name, &on, move || ctx.request_repaint()));
        self.apply_cross();
    }

    /// Abre la invitación de un enlace cuando se puede: con la guía hecha, la cuenta conectada y
    /// sin otra ventana delante.
    fn answer_invite(&mut self) {
        if self.setup.is_some() || self.api.is_none() || !matches!(self.dialog, None | Some(Dialog::Jam { .. })) || self.jam.as_ref().is_some_and(|j| !j.ready()) {
            return;
        }
        let Some(code) = crate::link::take() else { return };
        if self.mini {
            crate::views::toggle_mini(self, &self.ctx.clone());
        }
        if self.jam.as_ref().is_some_and(|j| j.code == code) {
            self.show_queue = true;
            return self.notify("Ya estás en ese Jam", false);
        }
        self.dialog = Some(Dialog::Jam { name: self.config.nick.clone(), code, invited: true });
    }

    pub(crate) fn leave_jam(&mut self) {
        // Al soltarlo se cierra la conexión. Lo que suena sigue sonando.
        self.jam = None;
        self.apply_cross();
    }

    pub(crate) fn jam_send(&self, what: serde_json::Value) {
        if let Some(j) = &self.jam {
            j.send(what);
        }
    }

    fn jam_control(&mut self, c: &Ctl) {
        let Some(j) = &self.jam else { return };
        let why = match c {
            Ctl::Shuffle(_) | Ctl::Repeat(_) => "En un Jam no hay aleatorio ni repetición.",
            _ if !j.is_host() => "Solo quien creó el Jam puede parar o cambiar la música.",
            _ if !j.live => "Sin conexión con el Jam. Volviendo a entrar…",
            _ if j.current().is_none() => "Pon una canción para empezar.",
            _ => "",
        };
        if !why.is_empty() {
            return self.notify(why, false);
        }
        j.send(match c {
            Ctl::TogglePlay => json!({ "t": if j.playing { "pause" } else { "play" } }),
            Ctl::Next => json!({ "t": "next" }),
            Ctl::Prev => json!({ "t": "prev" }),
            Ctl::Seek(ms) => json!({ "t": "seek", "ms": ms }),
            _ => return,
        });
    }

    /// Lo que se manda poner con un Jam abierto va a su cola; quien manda, lo pone ya.
    fn jam_play(&mut self, req: PlayReq) {
        let shuffle = req.shuffle == Some(true);
        self.jam_find(
            move |api| {
                let PlayReq { full, uris, context_uri, offset, .. } = req;
                let mut list = full;
                if let Some(c) = context_uri.filter(|_| list.is_empty()) {
                    api.context(&c, &mut |_, t| list.extend(t))?;
                }
                if list.is_empty() {
                    list = api.songs(&uris[..uris.len().min(MAX_LIST)])?;
                }
                if let Some(at) = offset.and_then(|o| list.iter().position(|t| t.uri == o)) {
                    list.drain(..at);
                }
                if shuffle {
                    use rand::seq::SliceRandom;
                    list.shuffle(&mut rand::thread_rng());
                }
                Ok(list)
            },
            true,
        );
    }

    fn jam_find(&self, f: impl FnOnce(&Api) -> anyhow::Result<Vec<Track>> + Send + 'static, now: bool) {
        self.spawn(move |api| match f(api) {
            Ok(list) => Msg::JamSongs(list.iter().filter_map(Song::of).take(MAX_LIST).collect(), now),
            Err(e) => Self::err(e),
        });
    }

    fn jam_add(&mut self, songs: &[Song], now: bool) {
        let Some(j) = &self.jam else { return };
        if songs.is_empty() {
            return self.notify("En un Jam solo se pueden poner canciones.", true);
        }
        if !j.live {
            return self.notify("Sin conexión con el Jam. Volviendo a entrar…", true);
        }
        let now = now && j.is_host();
        j.add(songs, now);
        if !now {
            let n = songs.len();
            self.notify(if n == 1 { "Añadida al Jam".into() } else { format!("{n} canciones añadidas al Jam") }, false);
        }
    }

    /// Mantiene este reproductor donde va el Jam.
    fn follow_jam(&mut self) {
        let Some(mut j) = self.jam.take() else { return };
        for n in j.hear() {
            match n {
                News::Joined => {
                    self.dj.on = false;
                    self.show_queue = true;
                    if matches!(self.dialog, Some(Dialog::Jam { .. })) {
                        self.dialog = None;
                    }
                    if self.now.repeat != Repeat::Off {
                        self.command(Ctl::Repeat(Repeat::Off));
                    }
                    // Al crearlo, sigue lo que ya sonaba.
                    if j.is_host() && j.songs.is_empty() && self.now.playing && api::is_song(&self.now.uri) {
                        let n = &self.now;
                        let song = Song { uri: n.uri.clone(), title: n.title.clone(), artists: n.artists.clone(), ms: n.duration_ms, cover: n.cover_large.clone(), ..Default::default() };
                        j.add(&[song], true);
                        j.send(json!({ "t": "seek", "ms": n.position() + 400 }));
                    }
                }
                News::People(what) => self.notify(what, false),
                News::Refused(why) => self.notify(why, true),
                News::Over(why) => {
                    self.apply_cross();
                    return self.notify(why, true);
                }
            }
        }
        if !j.ready() {
            self.jam = Some(j);
            return;
        }
        j.songs.iter().for_each(|s| {
            crate::views::need_fonts(&self.ctx, &s.title);
            crate::views::need_fonts(&self.ctx, &s.artists);
        });
        for s in j.to_find() {
            let own = owner(&s.uri);
            // Suena tal cual si se tiene ese servicio.
            if self.config.fused || own == self.config.service {
                j.mine.insert(s.uri.clone(), Mine::Here(s.uri));
                continue;
            }
            let on = self.config.service;
            self.spawn(move |api| {
                let mine = match api.equivalent(&s.track(&s.uri), on) {
                    Ok(Match::Same(uri)) => Mine::Here(uri),
                    _ => Mine::Missing,
                };
                Msg::JamMine(s.uri, mine)
            });
        }
        if let Some(s) = j.current().filter(|s| j.warned != s.id && j.mine.get(&s.uri) == Some(&Mine::Missing)) {
            let text = format!("«{}» no está en {}. Seguirás con la próxima.", s.title, self.config.service.name());
            j.warned = s.id;
            self.notify(text, false);
        }
        j.check_end();
        let n = &self.now;
        let have = Have { uri: n.uri.clone(), title: n.title.clone(), pos: n.position() as i64, ms: n.duration_ms as i64, playing: n.playing, stalled: n.stalled, exact: self.soloist_in_control() };
        match j.step(&have) {
            Step::Nothing => {}
            step @ (Step::Load(_) | Step::Ahead) => {
                let (skip, position_ms) = if let Step::Load(ms) = step { (0, ms) } else { (1, 0) };
                let full = j.list(skip);
                let uris: Vec<String> = full.iter().map(|t| t.uri.clone()).take(MAX_URIS).collect();
                j.driver.loaded(uris.iter().cloned());
                self.play(PlayReq { uris, position_ms, shuffle: Some(false), full, jam: true, ..Default::default() });
            }
            Step::Seek(ms) => self.command(Ctl::Seek(ms)),
            Step::Resume | Step::Pause => self.command(Ctl::TogglePlay),
            Step::Queue(uri) => {
                if self.soloist_in_control() {
                    self.order(SoloistCommand::AddToQueue(uri));
                } else {
                    self.spawn(move |api| Self::control_result(api.queue(&uri)));
                }
            }
        }
        self.jam = Some(j);
    }

    /// Salta hasta la canción `index` de la cola.
    pub(crate) fn skip_to(&mut self, index: usize) {
        if self.soloist_in_control() {
            (0..=index).for_each(|_| self.order(SoloistCommand::Next));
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
        } else if self.sol.is_active {
            self.order(SoloistCommand::Volume(v));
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
        // En un Jam cada uno tiene su volumen; lo demás es de todos.
        if self.jam.is_some() && !matches!(c, Ctl::Volume(_)) {
            return self.jam_control(&c);
        }
        self.command(c);
    }

    /// Lo hace de verdad en el reproductor.
    fn command(&mut self, c: Ctl) {
        // Actualización optimista para que la interfaz responda al instante.
        match &c {
            Ctl::TogglePlay => {
                let p = !self.now.playing;
                self.now.set_playing(p);
            }
            Ctl::Seek(ms) => self.now.set_position(*ms),
            Ctl::Volume(v) => {
                self.now.volume = *v;
                if self.tube.is_some() {
                    self.config.youtube_volume = *v;
                    self.config.save();
                }
            }
            Ctl::Shuffle(on) => self.now.shuffle = *on,
            Ctl::Repeat(r) => self.now.repeat = *r,
            Ctl::Next | Ctl::Prev => {}
        }

        if self.should_use_soloist() {
            if self.config.fused && !self.sol.is_active && matches!(c, Ctl::TogglePlay) && self.now.playing && !self.now.uri.is_empty() {
                // Retomar aquí lo último que sonó.
                let context_uri = Some(self.now.context_uri.clone()).filter(|c| !c.is_empty());
                let (uri, position_ms) = (self.now.uri.clone(), self.now.position());
                return self.play(PlayReq { context_uri, uris: vec![uri.clone()], offset: Some(uri), position_ms, jam: self.jam.is_some(), ..Default::default() });
            }
            let s = |c| self.order(c);
            if !self.sol.is_active {
                // Tiene la sesión pero no es el dispositivo activo: lo activamos.
                s(SoloistCommand::Activate);
                if matches!(c, Ctl::TogglePlay) && self.now.playing && !self.now.uri.is_empty() {
                    s(SoloistCommand::Play(Some(self.now.uri.clone())));
                    if self.now.position() > 0 {
                        s(SoloistCommand::Seek(self.now.position()));
                    }
                    return;
                }
            }
            s(match c {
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
        let in_library = !api::is_song(&uri) && !uri.starts_with("spotify:episode:");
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

    pub(crate) fn delete_playlist(&mut self, uri: String) {
        self.saved.remove(&uri);
        self.spawn(move |api| match api.delete_playlist(&uri) {
            Ok(()) => Msg::LibraryChanged("Playlist eliminada".into()),
            Err(e) => Self::err(e),
        });
    }

    pub(crate) fn save_playlist_dialog(&mut self) {
        let Some(Dialog::Playlist(f)) = self.dialog.take() else { return };
        let PlaylistForm { id, name, description, public, on, add, picture, .. } = f;
        let twin = add.first().and_then(|u| self.twin_of(u));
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
        self.spawn_stream(move |api, send| match id {
            Some(id) => send(match api.edit_playlist(&id, &name, description.trim(), public) {
                Ok(()) => Msg::ContentChanged(match send_picture(api, &id) {
                    None => "Playlist actualizada".into(),
                    Some(e) => format!("Error con la imagen: {e}"),
                }),
                Err(e) => Self::err(e),
            }),
            None => {
                let p = match api.create_playlist(on, &name, description.trim(), public) {
                    Ok(p) => p,
                    Err(e) => return send(Self::err(e)),
                };
                let mut doubt = None;
                for uri in add {
                    match put(api, &p.id, &p.name, uri, twin.clone()) {
                        Ok(Put::Done) => {}
                        Ok(Put::Doubt(d)) => doubt = Some(d),
                        Err(e) => send(Self::err(e)),
                    }
                }
                let e = send_picture(api, &p.id);
                send(Msg::PlaylistCreated(p, e));
                doubt.into_iter().for_each(|d| send(Msg::Doubt(d)));
            }
        });
    }

    /// La misma canción en el otro servicio, si ya se sabe por lo que hay en pantalla.
    fn twin_of(&self, uri: &str) -> Option<String> {
        let found = self.search.iter().flat_map(|s| &s.tracks).flat_map(|p| &p.items);
        let shown: &[Track] = match &self.content {
            Content::Home { recent, .. } => recent,
            _ => &[],
        };
        found.chain(shown).chain(self.dj.tracks()).find(|t| t.uri == uri)?.twin.clone()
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
        let twin = self.twin_of(&uri);
        self.spawn(move |api| match put(api, &id, &name, uri, twin) {
            Ok(Put::Doubt(d)) => Msg::Doubt(d),
            Ok(Put::Done) if open => Msg::ContentChanged(format!("Añadida a «{name}»")),
            Ok(Put::Done) => Msg::Info(format!("Añadida a «{name}»")),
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
        if self.soloist_in_control() {
            self.order(SoloistCommand::GetQueue);
        } else {
            self.spawn(|api| match api.play_queue() {
                Ok(q) => Msg::Queue(q),
                Err(_) => Msg::Info(String::new()),
            });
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
        if self.config.fused && owner(&self.now.uri) == Service::Youtube && self.sol.is_active {
            return self.notify("Las canciones de YouTube Music solo pueden sonar en este PC.", true);
        }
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
                Msg::LoggedIn(api, ..) if api.is_fused() != self.config.fused || api.only_youtube() != self.youtube() => {
                    // Se entró en el otro servicio, o es de uno que ya no se usa.
                    let of = if api.only_youtube() { Service::Youtube } else { Service::Spotify };
                    if !api.is_fused() && self.login_pending && self.login_of == of {
                        self.login_pending = false;
                        self.links[of as usize] = true;
                        if self.config.fused {
                            self.change(|_| {});
                        }
                        self.notify(format!("{} conectado", of.name()), false);
                    }
                }
                // Se volvió a preguntar por la cuenta que faltaba y sigue sin responder.
                Msg::LoggedIn(api, _, None) if api.is_fused() && self.user.is_some() => {
                    self.profile_pending = false;
                    self.last_profile = Instant::now();
                }
                Msg::LoggedIn(api, user, other) => {
                    let same = api.catalog().is_none_or(|c| self.tube.as_ref().is_some_and(|t| t.plays_from(c)));
                    self.login_pending = false;
                    self.session_expired = false;
                    self.profile_pending = false;
                    self.links[self.config.service as usize] = true;
                    self.api = Some(api);
                    self.user = Some(user);
                    self.tube_user = other;
                    if !same {
                        self.start_tube();
                    }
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
                    if is_expired(&e) {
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
                    if is_expired(&e) {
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
                        Content::Home { recent, top_tracks, mixes, .. } => {
                            mixes.iter().for_each(|p| crate::views::need_fonts(&self.ctx, &p.name));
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
                    if self.view == View::Liked || self.view == View::Playlist("LM".into()) {
                        self.saved.extend(t.iter().map(|t| (t.uri.clone(), true)));
                    }
                    if let Content::Tracks(l) = &mut self.content {
                        l.tracks.append(&mut t);
                    }
                }
                Msg::Loaded(seq) if self.is_current(seq) => self.loading = false,
                Msg::LoadFailed(seq, e) if self.is_current(seq) => {
                    self.loading = false;
                    if is_expired(&e) {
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
                    if is_expired(&e) {
                        self.handle_error(e);
                    }
                }
                Msg::Saved(list) => self.saved.extend(list),
                Msg::SavedFailed(uris) => uris.iter().for_each(|u| {
                    self.asked_saved.remove(u);
                }),
                Msg::PlayFallback(uri, err) => {
                    if is_expired(&err) {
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
                Msg::Doubt(d) if d.options.is_empty() => {
                    self.notify(format!("«{}» no está en {}", d.song, owner(&d.id).name()), true);
                }
                Msg::JamSongs(songs, now) => self.jam_add(&songs, now),
            Msg::JamMine(uri, mine) => {
                if let Some(j) = &mut self.jam {
                    j.mine.insert(uri, mine);
                }
            }
            Msg::Doubt(d) => {
                    d.options.iter().for_each(|t| self.fonts_for(t));
                    self.dialog = Some(Dialog::Choose(d));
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
        while let Some(e) = self.side_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.hear_side(e);
        }
        for (of, e) in self.api.as_ref().map(|a| a.troubles()).unwrap_or_default() {
            if is_expired(&e) {
                self.handle_error(e);
                break;
            }
            // Falló uno de los dos: se ve lo del otro, y basta con decirlo de vez en cuando.
            if self.last_trouble.is_none_or(|t| t.elapsed() > Duration::from_secs(120)) {
                self.last_trouble = Some(Instant::now());
                self.notify(format!("{} no responde. De momento ves solo lo de {}.", of.name(), of.other().name()), true);
            }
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
                self.leave_jam();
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
        self.answer_invite();
        // Sondeo de la Web API solo cuando NO controlamos vía Soloist (modo mando).
        if self.user.is_some() && !self.youtube() && !self.soloist_in_control() && !self.poll_pending {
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
        let missing = self.user.is_none() || (self.config.fused && self.tube_user.is_none());
        let wait = Duration::from_secs(if self.user.is_none() { 15 } else { 60 });
        if self.api.is_some() && missing && !self.profile_pending && self.last_profile.elapsed() > wait {
            self.load_profile();
        }
        self.follow_dj();
        self.follow_jam();
        self.ask_saved();
        if self.counting() {
            self.count();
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
            self.reset_sol(format!("El reproductor se cerró (código {code})"));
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
                self.leave_jam();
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

fn forget_session(of: Service) {
    match of {
        Service::Youtube => youtube::session::Session::delete(),
        Service::Spotify => Tokens::delete(),
    }
}

/// Lo escuchado; con los dos servicios, primero Spotify y aparte YouTube Music.
fn load_stats(c: &Config) -> (Stats, Option<Stats>) {
    if c.fused { (Stats::load(Service::Spotify), Some(Stats::load(Service::Youtube))) } else { (Stats::load(c.service), None) }
}

enum Put {
    Done,
    Doubt(Doubt),
}

/// Añade una canción a una playlist. Si es del otro servicio, busca antes su equivalente.
fn put(api: &Api, id: &str, name: &str, uri: String, twin: Option<String>) -> anyhow::Result<Put> {
    let on = owner(id);
    let uri = if owner(&uri) == on || !api.is_fused() {
        uri
    } else if let Some(t) = twin.filter(|t| owner(t) == on) {
        t
    } else {
        let song = api.songs(&[uri])?.pop().ok_or_else(|| anyhow::anyhow!("Esa canción ya no está disponible."))?;
        match api.equivalent(&song, on)? {
            Match::Same(uri) => uri,
            Match::Maybe(options) => return Ok(Put::Doubt(Doubt { id: id.into(), name: name.into(), song: song.name, options })),
        }
    };
    api.add_to_playlist(id, &[uri])?;
    Ok(Put::Done)
}

fn is_expired(e: &str) -> bool {
    e.starts_with(auth::EXPIRED) || e.starts_with(youtube::session::EXPIRED)
}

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

/// Las descripciones de playlists traen HTML (enlaces y entidades).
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
        self.finish_stats();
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
        let next = match &self.jam {
            // Cerca de un cambio de canción hay que ser puntual.
            Some(j) if j.playing && j.at_edge() => 100,
            Some(_) => 400,
            None if self.now.playing => 500,
            None => 1500,
        };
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
        assert_eq!(View::from_uri("youtube:playlist:LM"), Some(View::Playlist("LM".into())));
        assert_eq!(View::from_uri("youtube:artist:UCx"), Some(View::Artist("UCx".into())));
        assert_eq!(View::from_uri(""), None);
    }

    #[test]
    fn cleans_descriptions() {
        assert_eq!(plain_text("A &amp; <a href=\"x\">B</a>"), "A & B");
    }
}
