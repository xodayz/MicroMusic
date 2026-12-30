//! Los Jams: varias personas oyendo lo mismo a la vez, cada una desde su cuenta.
//!
//! El servidor (carpeta `servidor`) solo dice qué canción toca y desde cuándo. Aquí se calcula por
//! dónde debería ir la música y qué hacerle al reproductor de esta app para que coincida.

use crate::api::{self, AlbumRef, ArtistRef, Image, Track};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use crate::config::Service;
use std::collections::{HashMap, VecDeque};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// Dónde están las salas. Vacío = esta versión no trae Jams.
const SERVER: &str = "https://micromusic-jam.micromusic.workers.dev";

fn server() -> String {
    #[cfg(any(test, feature = "pruebas"))]
    if let Ok(s) = std::env::var("MICROMUSIC_JAM") {
        return s;
    }
    SERVER.to_owned()
}

pub fn available() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !server().is_empty())
}

/// Lo que se añade de una vez al poner una lista entera.
pub const MAX_LIST: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub id: u64,
    pub uri: String,
    pub title: String,
    pub artists: String,
    pub ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// La misma en el otro servicio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twin: Option<String>,
    /// Quién la puso: su nombre y su id.
    pub by: String,
    pub owner: String,
}

impl Song {
    pub fn of(t: &Track) -> Option<Self> {
        (api::is_song(&t.uri) && !t.is_local && t.duration_ms > 0).then(|| Self {
            uri: t.uri.clone(),
            title: t.name.clone(),
            artists: api::artist_names(&t.artists),
            ms: t.duration_ms,
            cover: t.cover(300),
            twin: t.twin.clone(),
            ..Default::default()
        })
    }

    pub fn track(&self, uri: &str) -> Track {
        let artists = self.artists.split(", ").map(|n| ArtistRef { name: n.into(), uri: String::new() }).collect();
        let images = self.cover.iter().map(|u| Image { url: u.clone(), ..Default::default() }).collect();
        let album = Some(AlbumRef { images: Some(images), ..Default::default() });
        Track { uri: uri.into(), name: self.title.clone(), artists, duration_ms: self.ms, album, twin: self.twin.clone(), ..Default::default() }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Member {
    pub id: String,
    pub name: String,
    pub host: bool,
    /// Dónde escucha: un servicio, o los dos.
    #[serde(default)]
    pub on: Vec<Service>,
}

/// Lo que cuenta el hilo de la conexión.
enum Heard {
    /// Se creó la sala: su código.
    Room(String),
    Up,
    Down,
    /// Lo que va adelantado el reloj del servidor respecto a `clock`.
    Offset(i64),
    Said(Value),
    /// No se puede seguir: por qué.
    Over(String),
}

/// Milisegundos desde que se abrió la app. A diferencia de la hora de Windows, no da saltos.
fn clock() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as i64
}

/// La canción en el servicio de cada uno.
#[derive(Clone, Debug, PartialEq)]
pub enum Mine {
    Looking,
    Here(String),
    Missing,
}

#[derive(Debug, PartialEq)]
pub enum News {
    Joined,
    /// Alguien entró o salió.
    People(String),
    Refused(String),
    Over(String),
}

pub struct Jam {
    pub code: String,
    pub me: String,
    pub songs: Vec<Song>,
    pub at: usize,
    pub playing: bool,
    pub members: Vec<Member>,
    /// Conectado ahora mismo. Si se corta, se vuelve a entrar solo.
    pub live: bool,
    /// Qué versión le toca a esta cuenta de cada canción.
    pub mine: HashMap<String, Mine>,
    /// La canción por la que ya se avisó de que falta.
    pub warned: u64,
    /// Posición de la canción (`ms`) cuando el reloj del servidor marcaba `when`.
    ms: i64,
    when: i64,
    offset: i64,
    ended: (u64, i64),
    pub driver: Driver,
    to: Sender<Value>,
    from: Receiver<Heard>,
}

impl Jam {
    /// Entra en la sala `code`, o crea una si está vacío.
    pub fn enter(code: &str, name: &str, on: &[Service], wake: impl Fn() + Send + 'static) -> Self {
        let (to, orders) = channel();
        let (tell, from) = channel();
        let (code, name) = (code.trim().to_uppercase(), name.trim().to_owned());
        let wanted = code.clone();
        let on = on.to_vec();
        std::thread::spawn(move || {
            let say = |h| {
                let ok = tell.send(h).is_ok();
                wake();
                ok
            };
            if let Err(e) = stay(wanted, &name, &on, &orders, &say) {
                say(Heard::Over(e.to_string()));
            }
        });
        Self::with(code, to, from)
    }

    fn with(code: String, to: Sender<Value>, from: Receiver<Heard>) -> Self {
        Self {
            code,
            me: String::new(),
            songs: Vec::new(),
            at: 0,
            playing: false,
            members: Vec::new(),
            live: false,
            mine: HashMap::new(),
            warned: 0,
            ms: 0,
            when: 0,
            offset: 0,
            ended: (0, 0),
            driver: Driver::default(),
            to,
            from,
        }
    }

    pub fn send(&self, what: Value) {
        let _ = self.to.send(what);
    }

    pub fn add(&self, songs: &[Song], now: bool) {
        self.send(json!({ "t": "add", "songs": songs, "now": now }));
    }

    /// El enlace de la invitación: abre una página, y desde ella la app.
    pub fn link(&self) -> String {
        format!("{}/j/{}", server(), self.code)
    }

    pub fn is_host(&self) -> bool {
        self.members.iter().any(|m| m.host && m.id == self.me)
    }

    /// Ya dentro: se sabe quién hay y qué suena.
    pub fn ready(&self) -> bool {
        !self.me.is_empty() && !self.members.is_empty()
    }

    pub fn current(&self) -> Option<&Song> {
        self.songs.get(self.at)
    }

    /// Por dónde debería ir la canción. Negativo: aún no ha empezado.
    pub fn position(&self) -> i64 {
        if self.playing { self.ms + clock() + self.offset - self.when } else { self.ms }
    }

    /// A punto de cambiar de canción, o de empezarla.
    pub fn at_edge(&self) -> bool {
        let pos = self.position();
        pos < 1000 || self.current().is_some_and(|s| s.ms as i64 - pos < 1500)
    }

    pub fn hear(&mut self) -> Vec<News> {
        let mut news = Vec::new();
        loop {
            match self.from.try_recv() {
                Ok(h) => news.extend(self.take(h)),
                Err(_) => return news,
            }
        }
    }

    fn take(&mut self, h: Heard) -> Option<News> {
        match h {
            Heard::Room(code) => self.code = code,
            Heard::Up => self.live = true,
            Heard::Down => self.live = false,
            Heard::Offset(o) => self.offset = o,
            Heard::Over(why) => return Some(News::Over(why)),
            Heard::Said(v) => return self.said(&v),
        }
        None
    }

    fn said(&mut self, v: &Value) -> Option<News> {
        match v["t"].as_str()? {
            "you" => self.me = v["id"].as_str()?.to_owned(),
            "queue" => {
                self.songs = Vec::deserialize(&v["songs"]).ok()?;
                self.at = v["at"].as_u64()? as usize;
                let songs = &self.songs;
                self.mine.retain(|uri, _| songs.iter().any(|s| s.uri == *uri));
            }
            "state" => {
                self.at = v["at"].as_u64()? as usize;
                self.playing = v["playing"].as_bool()?;
                self.ms = v["ms"].as_i64()?;
                self.when = v["now"].as_i64()?;
                let before = std::mem::replace(&mut self.members, Vec::deserialize(&v["members"]).ok()?);
                if before.is_empty() {
                    return Some(News::Joined);
                }
                let missing = |a: &[Member], b: &[Member]| a.iter().find(|m| m.id != self.me && !b.iter().any(|o| o.id == m.id)).map(|m| m.name.clone());
                if let Some(n) = missing(&self.members, &before) {
                    return Some(News::People(format!("{n} se unió al Jam")));
                }
                if let Some(n) = missing(&before, &self.members) {
                    return Some(News::People(format!("{n} salió del Jam")));
                }
            }
            "no" => return Some(News::Refused(v["why"].as_str()?.to_owned())),
            _ => {}
        }
        None
    }

    /// Avisa al servidor de que la canción se acabó. Lo hacen todos; cuenta el primero.
    pub fn check_end(&mut self) {
        let Some((id, ms)) = self.current().map(|s| (s.id, s.ms as i64)) else { return };
        if !self.playing || !self.live || self.position() < ms || (self.ended.0 == id && clock() - self.ended.1 < 3000) {
            return;
        }
        self.ended = (id, clock());
        self.send(json!({ "t": "ended", "id": id }));
    }

    /// Las canciones cuya versión hay que buscar ya: la que suena y las siguientes.
    pub fn to_find(&mut self) -> Vec<Song> {
        let list: Vec<Song> = self.songs.iter().skip(self.at).take(4).filter(|s| !self.mine.contains_key(&s.uri)).cloned().collect();
        for s in &list {
            self.mine.insert(s.uri.clone(), Mine::Looking);
        }
        list
    }

    fn here(&self, i: usize) -> Option<&str> {
        match self.songs.get(i).and_then(|s| self.mine.get(&s.uri)) {
            Some(Mine::Here(u)) => Some(u),
            _ => None,
        }
    }

    /// La que suena y las que van detrás, hasta la primera que aún no se sepa si está.
    /// Entre dos de Spotify se corta: se mezclan solas unos segundos antes, y aquí todos tienen que
    /// cambiar a la vez.
    pub fn list(&self, skip: usize) -> Vec<Track> {
        let mut all: Vec<Track> = (self.at + skip..self.songs.len()).map_while(|i| self.here(i).map(|u| self.songs[i].track(u))).collect();
        let cut = all.windows(2).position(|w| blends(&w[0].uri, &w[1].uri));
        all.truncate(cut.map_or(all.len(), |i| i + 1));
        all
    }

    /// Qué hacer ahora con el reproductor de aquí.
    pub fn step(&mut self, have: &Have) -> Step {
        let want = Want {
            uri: self.here(self.at).map(str::to_owned),
            next: self.here(self.at + 1).map(str::to_owned),
            title: self.current().map(|s| s.title.clone()).unwrap_or_default(),
            ms: self.current().map_or(0, |s| s.ms as i64),
            pos: self.position(),
            playing: self.playing && self.current().is_some(),
        };
        self.driver.step(&want, have, clock())
    }
}

/// ¿Las mezclaría Spotify por su cuenta?
fn blends(a: &str, b: &str) -> bool {
    [a, b].iter().all(|u| crate::fusion::owner(u) == Service::Spotify)
}

struct Want {
    uri: Option<String>,
    next: Option<String>,
    title: String,
    ms: i64,
    pos: i64,
    playing: bool,
}

/// Cómo está el reproductor de esta app.
pub struct Have {
    pub uri: String,
    pub title: String,
    pub pos: i64,
    pub ms: i64,
    pub playing: bool,
    /// Debería sonar, pero espera a la red.
    pub stalled: bool,
    /// Suena aquí: la posición es de fiar.
    pub exact: bool,
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Nothing,
    /// Poner la lista del Jam desde ese punto.
    Load(u64),
    /// Poner ya la siguiente, para que empiece a su hora.
    Ahead,
    Seek(u64),
    Resume,
    Pause,
    /// Meterla en la cola para que entre sin hueco.
    Queue(String),
}

/// Lleva el reproductor adonde va el Jam, corrigiendo lo menos posible: cada corrección se oye.
pub struct Driver {
    /// Lo que tarda esta app en sonar al cargar una canción, y al moverse dentro de ella. Se
    /// aprende de las veces anteriores.
    lag: [i64; 2],
    learned: [bool; 2],
    /// Última corrección, y hasta cuándo se espera a ver qué efecto tuvo.
    until: i64,
    /// Se acaba de cargar (0) o mover (1): la próxima medida dice cuánto tarda.
    measure: Option<usize>,
    /// Lo que el reproductor pondrá por su cuenta detrás de la actual.
    chain: VecDeque<String>,
    last: String,
}

impl Default for Driver {
    fn default() -> Self {
        // Lo normal hasta que se mida: un par de segundos al cargar y nada al moverse.
        Self { lag: [1800, 0], learned: [false; 2], until: 0, measure: None, chain: VecDeque::new(), last: String::new() }
    }
}

/// Desfase que no se corrige. Por debajo se notaría más el salto que la diferencia.
const DRIFT: i64 = 500;
/// Lo mismo cuando suena en otro dispositivo, que solo dice por dónde va cada pocos segundos.
const ROUGH: i64 = 2000;
const LOAD: usize = 0;
const MOVE: usize = 1;
/// Final de canción en el que se deja que la app cambie sola.
const TAIL: i64 = 4000;

impl Driver {
    /// Lo cargado: `uris` empieza por la que suena.
    pub fn loaded(&mut self, uris: impl Iterator<Item = String>) {
        self.chain = uris.skip(1).collect();
    }

    fn hold(&mut self, now: i64, ms: i64) {
        self.until = now + ms;
    }

    fn step(&mut self, want: &Want, have: &Have, now: i64) -> Step {
        // Spotify a veces cambia la dirección por la de la misma canción en otro disco.
        let same = want.uri.as_ref().is_some_and(|u| *u == have.uri || (!want.title.is_empty() && crate::app::fold(&want.title) == crate::app::fold(&have.title)));
        if have.uri != self.last {
            self.last.clone_from(&have.uri);
            if self.chain.front() == Some(&have.uri) {
                self.chain.pop_front();
            }
        }
        let waiting = now < self.until;
        if !want.playing || want.uri.is_none() {
            // En pausa, sin nada que poner, o esperando a la siguiente porque esta no está aquí.
            if have.playing && !waiting {
                self.hold(now, 1500);
                return Step::Pause;
            }
            if same && !waiting && !want.playing && (have.pos - want.pos).abs() > DRIFT {
                self.hold(now, 3000);
                return Step::Seek(want.pos.max(0) as u64);
            }
            return Step::Nothing;
        }
        if waiting {
            return Step::Nothing;
        }
        if !same {
            // Se adelantó sola a la siguiente, o aún apura la anterior.
            let ahead = want.next.as_deref() == Some(have.uri.as_str()) && want.ms - want.pos < TAIL;
            let behind = have.playing && want.pos < TAIL / 2 && have.ms - have.pos < TAIL / 2 && self.chain.front() == want.uri.as_ref();
            if ahead || behind || want.pos + self.lag[LOAD] < 0 {
                return Step::Nothing;
            }
            self.measure = Some(LOAD);
            self.hold(now, 4000);
            return Step::Load((want.pos + self.lag[LOAD]).max(0) as u64);
        }
        if want.pos < 0 || have.stalled {
            return Step::Nothing;
        }
        if !have.playing {
            // Acabó un poco antes que las demás.
            if want.ms - want.pos < TAIL / 2 {
                return Step::Nothing;
            }
            self.hold(now, 2500);
            return Step::Resume;
        }
        let late = want.pos - have.pos;
        if let Some(how) = self.measure.take().filter(|_| late.abs() < 8000) {
            // La mitad de lo que falte: una sola medida mala no lo descoloca.
            let part = if std::mem::replace(&mut self.learned[how], true) { 2 } else { 1 };
            self.lag[how] = (self.lag[how] + late / part).clamp(0, 4000);
        }
        let left = want.ms - want.pos;
        if left <= self.lag[LOAD] && want.next.as_ref().is_some_and(|n| blends(&have.uri, n)) {
            self.measure = Some(LOAD);
            self.hold(now, left.max(0) + 3000);
            return Step::Ahead;
        }
        if late.abs() > (if have.exact { DRIFT } else { ROUGH }) && left > TAIL {
            self.measure = Some(MOVE);
            self.hold(now, 4000);
            return Step::Seek((want.pos + self.lag[MOVE]).max(0) as u64);
        }
        // Lo que va detrás cambió desde que se cargó.
        if let Some(next) = want.next.as_ref().filter(|n| (2000..20_000).contains(&left) && self.chain.front() != Some(n) && !blends(&have.uri, n)) {
            self.chain.push_front(next.clone());
            return Step::Queue(next.clone());
        }
        Step::Nothing
    }
}

// ───────────────────────────── La conexión ─────────────────────────────

fn token() -> String {
    use rand::Rng;
    rand::thread_rng().sample_iter(rand::distributions::Alphanumeric).take(24).map(char::from).collect()
}

const GONE: &str = "Ese Jam no existe o ya terminó.";

fn create() -> Result<(String, String)> {
    let v: Value = ureq::post(&format!("{}/rooms", server()))
        .timeout(Duration::from_secs(15))
        .call()
        .ok()
        .and_then(|r| r.into_json().ok())
        .context("No se pudo crear el Jam. Prueba otra vez en un momento.")?;
    let field = |n: &str| v[n].as_str().map(str::to_owned).context("El servidor de los Jams respondió algo raro.");
    Ok((field("code")?, field("key")?))
}

enum Cut {
    /// Se fue el usuario.
    Left,
    /// Se perdió la conexión: volver a entrar.
    Lost,
    /// No tiene arreglo.
    Refused(String),
}

fn stay(mut code: String, name: &str, on: &[Service], orders: &Receiver<Value>, say: &dyn Fn(Heard) -> bool) -> Result<()> {
    let mut key = String::new();
    if code.is_empty() {
        (code, key) = create()?;
        say(Heard::Room(code.clone()));
    } else if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(anyhow!("El código tiene 6 letras y números."));
    }
    let hello = json!({ "t": "hello", "name": name, "on": on, "key": key, "session": token() });
    let (mut tries, mut entered) = (0u32, false);
    loop {
        match visit(&code, &hello, orders, say) {
            (Cut::Left, _) => return Ok(()),
            (Cut::Refused(why), _) => return Err(anyhow!(why)),
            (Cut::Lost, was_in) => {
                entered |= was_in;
                tries = if was_in { 1 } else { tries + 1 };
                if !entered && tries >= 3 {
                    return Err(anyhow!("No hay conexión con el servidor de los Jams."));
                }
                if !say(Heard::Down) {
                    return Ok(());
                }
            }
        }
        // Cada vez más despacio, y sin guardar lo que se pida mientras tanto.
        let until = Instant::now() + Duration::from_secs(1 << tries.min(4));
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            if let Err(RecvTimeoutError::Disconnected) = orders.recv_timeout(left) {
                return Ok(());
            }
        }
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn connect(code: &str) -> std::result::Result<Socket, Cut> {
    let base = server();
    let url = format!("{}/rooms/{code}", base.replacen("http", "ws", 1));
    let at = url::Url::parse(&base).map_err(|_| Cut::Lost)?;
    let (host, port) = (at.host_str().ok_or(Cut::Lost)?, at.port_or_known_default().unwrap_or(443));
    let addresses = (host, port).to_socket_addrs().map_err(|_| Cut::Lost)?;
    let tcp = addresses.into_iter().find_map(|a| TcpStream::connect_timeout(&a, Duration::from_secs(8)).ok()).ok_or(Cut::Lost)?;
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));
    match tungstenite::client_tls_with_config(url, tcp, None, None) {
        Ok((mut ws, _)) => {
            // Corto, para alternar entre oír y hablar en un solo hilo. En Windows no vale
            // ponérselo a una copia de la conexión.
            let short = Some(Duration::from_millis(100));
            match ws.get_mut() {
                MaybeTlsStream::Plain(s) => s.set_read_timeout(short),
                MaybeTlsStream::Rustls(s) => s.sock.set_read_timeout(short),
                _ => Ok(()),
            }
            .map_err(|_| Cut::Lost)?;
            Ok(ws)
        }
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r))) => Err(match r.status().as_u16() {
            404 => Cut::Refused(GONE.into()),
            409 => Cut::Refused("Ese Jam está lleno.".into()),
            _ => Cut::Lost,
        }),
        Err(_) => Err(Cut::Lost),
    }
}

/// Una conexión, hasta que se corte. `true` si llegó a entrar en la sala.
fn visit(code: &str, hello: &Value, orders: &Receiver<Value>, say: &dyn Fn(Heard) -> bool) -> (Cut, bool) {
    let mut ws = match connect(code) {
        Ok(ws) => ws,
        Err(cut) => return (cut, false),
    };
    let mut inside = false;
    let send = |ws: &mut Socket, v: String| ws.send(Message::Text(v)).is_ok();
    let ask = || json!({ "t": "time", "c": clock() }).to_string();
    if !send(&mut ws, hello.to_string()) || !send(&mut ws, ask()) {
        return (Cut::Lost, false);
    }
    // La medida del reloj que menos tardó en ir y volver es la más fiable.
    let (mut best, mut asked) = (i64::MAX, 1);
    let (mut heard, mut pinged) = (Instant::now(), Instant::now());
    loop {
        loop {
            match orders.try_recv() {
                Ok(v) => {
                    if !send(&mut ws, v.to_string()) {
                        return (Cut::Lost, inside);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    return (Cut::Left, inside);
                }
            }
        }
        if pinged.elapsed() > Duration::from_secs(25) {
            pinged = Instant::now();
            if !send(&mut ws, "ping".into()) {
                return (Cut::Lost, inside);
            }
        }
        if heard.elapsed() > Duration::from_secs(60) {
            return (Cut::Lost, inside);
        }
        let text = match ws.read() {
            Ok(Message::Text(t)) => t,
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(_) => return (Cut::Lost, inside),
        };
        heard = Instant::now();
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        if v["t"] == "time" {
            let (Some(sent), Some(there)) = (v["c"].as_i64(), v["s"].as_i64()) else { continue };
            let trip = clock() - sent;
            if trip < best {
                best = trip;
                say(Heard::Offset(there + trip / 2 - clock()));
            }
            if asked < 5 {
                asked += 1;
                if !send(&mut ws, ask()) {
                    return (Cut::Lost, inside);
                }
            }
            continue;
        }
        if v["t"] == "you" {
            inside = true;
            say(Heard::Up);
        }
        if !say(Heard::Said(v)) {
            return (Cut::Left, inside);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(uri: &str, pos: i64) -> Want {
        Want { uri: Some(uri.into()), next: Some("n".into()), title: String::new(), ms: 200_000, pos, playing: true }
    }

    fn have(uri: &str, pos: i64) -> Have {
        Have { uri: uri.into(), title: String::new(), pos, ms: 200_000, playing: true, stalled: false, exact: true }
    }

    #[test]
    fn starts_on_time_and_learns_its_lag() {
        let mut d = Driver::default();
        assert_eq!(d.step(&want("a", -1900), &have("", 0), 0), Step::Nothing, "aún no toca");
        assert_eq!(d.step(&want("a", 0), &have("", 0), 1500), Step::Load(1800));
        d.loaded(["a", "n"].map(String::from).into_iter());
        assert_eq!(d.step(&want("a", 1000), &have("", 0), 2500), Step::Nothing, "se le da tiempo");
        // Entró 1,2 s tarde: se corrige, y la próxima vez se pide antes.
        assert_eq!(d.step(&want("a", 5200), &have("a", 4000), 6700), Step::Seek(5200));
        assert_eq!(d.step(&want("a", 12_000), &have("a", 11_900), 13_500), Step::Nothing);
        assert_eq!(d.step(&want("b", -1000), &have("a", 0), 20_000), Step::Load(2000), "con antelación");
    }

    #[test]
    fn lets_the_player_change_by_itself() {
        let mut d = Driver::default();
        d.loaded(["a", "n"].map(String::from).into_iter());
        assert_eq!(d.step(&want("a", 198_000), &have("n", 100), 0), Step::Nothing, "se adelantó un poco");
        assert_eq!(d.step(&want("a", 100_000), &have("n", 100), 0), Step::Load(101_800), "se fue a otra");
        let mut d = Driver::default();
        d.loaded(["a", "b"].map(String::from).into_iter());
        assert_eq!(d.step(&want("b", 300), &have("a", 199_500), 0), Step::Nothing, "apura la anterior");
    }

    #[test]
    fn queues_what_was_added_later() {
        let mut d = Driver::default();
        d.loaded(["youtube:track:a"].map(String::from).into_iter());
        assert_eq!(d.step(&want("youtube:track:a", 100_000), &have("youtube:track:a", 100_000), 0), Step::Nothing);
        assert_eq!(d.step(&want("youtube:track:a", 190_000), &have("youtube:track:a", 190_000), 0), Step::Queue("n".into()));
        assert_eq!(d.step(&want("youtube:track:a", 191_000), &have("youtube:track:a", 191_000), 0), Step::Nothing, "una vez");
    }

    #[test]
    fn two_from_spotify_do_not_blend_in_a_jam() {
        let (a, b) = ("spotify:track:a", "spotify:track:b");
        let at = |pos| Want { next: Some(b.into()), ..want(a, pos) };
        let mut d = Driver::default();
        d.loaded([a].map(String::from).into_iter());
        assert_eq!(d.step(&at(190_000), &have(a, 190_000), 0), Step::Nothing, "no se mete en su cola");
        assert_eq!(d.step(&at(198_300), &have(a, 198_300), 0), Step::Ahead);
        d.loaded([b].map(String::from).into_iter());
        assert_eq!(d.step(&at(199_900), &have(b, 0), 1600), Step::Nothing);
        assert_eq!(d.step(&want(b, 3100), &have(b, 3000), 4800), Step::Nothing);
    }

    #[test]
    fn pauses_with_the_others() {
        let mut d = Driver::default();
        let paused = Want { playing: false, ..want("a", 50_000) };
        assert_eq!(d.step(&paused, &have("a", 50_100), 0), Step::Pause);
        assert_eq!(d.step(&paused, &Have { playing: false, ..have("a", 50_100) }, 9000), Step::Nothing);
        assert_eq!(d.step(&want("a", 50_000), &Have { playing: false, ..have("a", 50_000) }, 9000), Step::Resume);
        // La canción no está en este servicio: silencio hasta la siguiente.
        let none = Want { uri: None, ..want("a", 5000) };
        assert_eq!(d.step(&none, &have("z", 0), 20_000), Step::Pause);
        assert_eq!(d.step(&none, &Have { playing: false, ..have("z", 0) }, 30_000), Step::Nothing);
    }

    /// Con el que usa todo el mundo: `cargo test internet -- --ignored`. Deja la sala
    /// quieta lo bastante para que Cloudflare la duerma y tenga que despertarla.
    #[test]
    #[ignore = "usa internet y el servidor publicado"]
    fn works_over_the_internet() {
        let until = |jams: &mut [&mut Jam], what: &str, ok: &dyn Fn(&[&mut Jam]) -> bool| {
            let t = Instant::now();
            while !ok(jams) {
                assert!(t.elapsed() < Duration::from_secs(15), "no pasó: {what}");
                jams.iter_mut().for_each(|j| j.hear().iter().for_each(|n| println!("{n:?}")));
                std::thread::sleep(Duration::from_millis(10));
            }
            println!("{what}: {} ms", t.elapsed().as_millis());
        };
        let mut ana = Jam::enter("", "Ana", &[Service::Youtube, Service::Spotify], || {});
        until(&mut [&mut ana], "crear", &|j| j[0].ready());
        let mut beto = Jam::enter(&ana.code, "Beto", &[Service::Youtube], || {});
        until(&mut [&mut ana, &mut beto], "entrar", &|j| j[0].members.len() == 2 && j[1].ready());
        let song = Song { uri: "youtube:track:prueba00001".into(), title: "Prueba".into(), artists: "Nadie".into(), ms: 200_000, ..Default::default() };
        beto.add(&[song], false);
        until(&mut [&mut ana, &mut beto], "sonar", &|j| j.iter().all(|j| j.playing));
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(25) {
            ana.hear();
            beto.hear();
            std::thread::sleep(Duration::from_millis(50));
        }
        let apart = (ana.position() - beto.position()).abs();
        println!("diferencia: {apart} ms");
        assert!(ana.live && beto.live && apart < 150);
        beto.send(json!({ "t": "pause" }));
        ana.send(json!({ "t": "seek", "ms": 90_000 }));
        until(&mut [&mut ana, &mut beto], "saltar", &|j| j[1].position() > 80_000);
        assert!(ana.playing, "quien no lo creó no puede pausar");
        ana.send(json!({ "t": "pause" }));
        until(&mut [&mut ana, &mut beto], "pausar", &|j| !j[1].playing);
        drop(ana);
        until(&mut [&mut beto], "quedarse", &|j| j[0].members.len() == 1 && j[0].is_host());
    }

    /// Con el servidor de verdad, en este PC. Sin Node instalado no se puede.
    #[test]
    fn talks_to_the_real_server() {
        use std::io::{BufRead, BufReader, Write};
        let Ok(mut node) = std::process::Command::new("node")
            .args(["servidor/test/local.js", "0"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            return;
        };
        let mut url = String::new();
        BufReader::new(node.stdout.as_mut().unwrap()).read_line(&mut url).unwrap();
        std::env::set_var("MICROMUSIC_JAM", url.trim());
        let until = |jams: &mut [&mut Jam], what: &str, ok: &dyn Fn(&[&mut Jam]) -> bool| {
            let t = Instant::now();
            while !ok(jams) {
                assert!(t.elapsed() < Duration::from_secs(8), "no pasó: {what}");
                jams.iter_mut().for_each(|j| j.hear().iter().for_each(|n| println!("{n:?}")));
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let mut ana = Jam::enter("", "Ana", &[Service::Youtube, Service::Spotify], || {});
        until(&mut [&mut ana], "crear", &|j| j[0].ready());
        let mut beto = Jam::enter(&ana.code.to_lowercase(), "Beto", &[Service::Youtube], || {});
        until(&mut [&mut ana, &mut beto], "entrar", &|j| j[0].members.len() == 2 && j[1].ready());
        assert!(ana.is_host() && !beto.is_host());
        assert_eq!(ana.members.iter().map(|m| m.on.as_slice()).collect::<Vec<_>>(), [&[Service::Spotify, Service::Youtube][..], &[Service::Youtube]]);
        let song = |n: u32| Song { uri: format!("youtube:track:abcdef{n}"), title: format!("N{n}"), artists: "Lía".into(), ms: 200_000, ..Default::default() };
        beto.add(&[song(1), song(2)], false);
        until(&mut [&mut ana, &mut beto], "sonar", &|j| j.iter().all(|j| j.playing && j.songs.len() == 2));
        assert_eq!((ana.songs[0].by.as_str(), ana.songs[0].owner == beto.me), ("Beto", true));
        std::thread::sleep(Duration::from_millis(300));
        until(&mut [&mut ana, &mut beto], "medir relojes", &|_| true);
        ana.hear();
        beto.hear();
        assert!((ana.position() - beto.position()).abs() < 60, "van a la vez: {} y {}", ana.position(), beto.position());
        ana.send(json!({ "t": "seek", "ms": 90_000 }));
        until(&mut [&mut ana, &mut beto], "saltar", &|j| j[1].position() > 80_000);
        // Se cae la red: vuelven solos, cada uno a su sitio y con la música por donde iba.
        let me = ana.me.clone();
        node.stdin.as_mut().unwrap().write_all(b"corta\n").unwrap();
        until(&mut [&mut ana, &mut beto], "notar el corte", &|j| j.iter().all(|j| !j.live));
        until(&mut [&mut ana, &mut beto], "volver", &|j| j.iter().all(|j| j.live && j.members.len() == 2));
        assert_eq!(ana.me, me);
        assert!(ana.is_host() && ana.position() > 90_000 && beto.position() > 90_000);
        // Quien sale deja de estar.
        drop(ana);
        until(&mut [&mut beto], "quedarse", &|j| j[0].members.len() == 1 && j[0].is_host());
        let lost = Jam::enter("ZZZZZZ", "Nadie", &[], || {});
        let t = Instant::now();
        let mut lost = lost;
        let why = loop {
            if let Some(News::Over(w)) = lost.hear().pop() {
                break w;
            }
            assert!(t.elapsed() < Duration::from_secs(8));
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(why, GONE);
        drop(node.stdin.take());
        let _ = node.wait();
    }

    #[test]
    fn follows_what_the_server_says() {
        let (to, sent) = channel();
        let (tell, from) = channel();
        let mut j = Jam::with("ABCDEF".into(), to, from);
        let state = |members: Value| Heard::Said(json!({ "t": "state", "now": 1_000_000, "at": 0, "song": 7, "playing": true, "ms": 5000, "members": members }));
        for h in [
            Heard::Up,
            Heard::Offset(1_000_000 - clock()),
            Heard::Said(json!({ "t": "you", "id": "yo" })),
            Heard::Said(json!({ "t": "queue", "at": 0, "songs": [{ "id": 7, "uri": "youtube:track:aaaaaa", "title": "Una", "artists": "Lía, Teo", "ms": 6000, "by": "Ana", "owner": "x" }] })),
            state(json!([{ "id": "yo", "name": "Yo", "host": true }])),
            state(json!([{ "id": "yo", "name": "Yo", "host": true }, { "id": "b", "name": "Beto", "host": false }])),
        ] {
            tell.send(h).ok();
        }
        assert_eq!(j.hear(), [News::Joined, News::People("Beto se unió al Jam".into())]);
        assert!(j.is_host() && j.ready());
        assert!((5000..5500).contains(&j.position()));
        assert_eq!(j.to_find().len(), 1);
        assert!(j.to_find().is_empty(), "ya se busca");
        assert!(j.list(0).is_empty());
        j.mine.insert("youtube:track:aaaaaa".into(), Mine::Here("spotify:track:bbbbbb".into()));
        let list = j.list(0);
        assert_eq!((list[0].uri.as_str(), list[0].artists.len()), ("spotify:track:bbbbbb", 2));
        j.offset += 2000;
        j.check_end();
        j.check_end();
        assert_eq!(sent.try_iter().collect::<Vec<_>>(), [json!({ "t": "ended", "id": 7 })], "una vez");
    }
}
