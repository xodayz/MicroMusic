//! Motor de audio: Spotify Soloist (cliente oficial sin interfaz).
//!
//! MicroMusic arranca `soloist.exe` como proceso hijo con su WebSocket local activado
//! (`--ws 127.0.0.1:0`), lee el puerto que eligió del archivo `ws.port` y mantiene
//! una conexión en un hilo propio:
//!   - los eventos JSON que llegan se convierten en `SoloistEvent` y van a la interfaz;
//!   - los comandos de la interfaz (`SoloistCommand`) se envían por el mismo socket.
//!
//! Referencia: https://developer.spotify.com/documentation/soloist/reference/websocket-api

use crate::config::{app_dir, now_millis};
use crate::mdns::Announcer;
use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

/// Información de una canción/álbum/playlist tal como la describe Soloist.
#[derive(Clone, Debug, Default)]
pub struct Entity {
    pub uri: String,
    pub name: String,
    pub artists: String,
    pub album: String,
    pub album_uri: String,
    pub artist_links: Vec<(String, String)>,
    pub cover: Option<String>,
    pub cover_large: Option<String>,
    pub duration_ms: u64,
}

impl Entity {
    fn from_json(v: &Value) -> Self {
        let d = &v["decorations"];
        let name_of = |e: &Value| e["decorations"]["identity"]["name"].as_str().unwrap_or("").to_owned();
        let covers = d["visual_identity"]["cover"].as_array();
        let cover_large = covers.and_then(|c| {
            c.iter()
                .find(|i| i["size"] == "large" || i["size"] == "xlarge")
                .and_then(|i| i["url"].as_str())
                .map(str::to_owned)
        });
        let artist_links: Vec<(String, String)> = d["creators"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|c| (name_of(&c["entity"]), c["entity"]["uri"].as_str().unwrap_or("").to_owned()))
                    .collect()
            })
            .unwrap_or_default();
        let cover = covers.and_then(|c| {
            c.iter()
                .find(|i| i["size"] == "default")
                .or_else(|| c.iter().find(|i| i["size"] == "large"))
                .or_else(|| c.first())
                .and_then(|i| i["url"].as_str())
                .map(str::to_owned)
        });
        Self {
            uri: v["uri"].as_str().unwrap_or("").to_owned(),
            name: d["identity"]["name"].as_str().unwrap_or("").to_owned(),
            artists: artist_links.iter().map(|a| a.0.as_str()).collect::<Vec<_>>().join(", "),
            artist_links,
            album: name_of(&d["parent"]["entity"]),
            album_uri: d["parent"]["entity"]["uri"].as_str().unwrap_or("").to_owned(),
            cover,
            cover_large,
            duration_ms: d["playback"]["duration_ms"].as_u64().unwrap_or(0),
        }
    }
}

#[derive(Clone, Debug)]
pub enum SoloistEvent {
    /// Conectado al WebSocket.
    Connected,
    /// El proceso terminó o se perdió la conexión.
    Stopped(String),
    Auth { logged_in: bool, is_active: bool },
    Track(Entity),
    Context(Entity),
    /// Calidad de audio actual ("very_high", "lossless"…), desde Soloist 2.1.
    Quality(String),
    Status(String),
    /// Posición actual (ya corregida al instante de recepción) y si avanza.
    Position { position_ms: u64, advancing: bool },
    Volume(u8),
    Options { shuffle: bool, repeat: String },
    Queue { previous: Vec<Entity>, upcoming: Vec<Entity> },
    Error(String),
}

#[derive(Clone, Debug)]
pub enum SoloistCommand {
    Play(Option<String>),
    Pause,
    Next,
    Prev,
    Seek(u64),
    Volume(u8),
    Shuffle(bool),
    /// "off" | "context" | "track"
    Repeat(String),
    AddToQueue(String),
    Activate,
    GetQueue,
    GetState,
}

impl SoloistCommand {
    fn to_json(&self) -> Vec<Value> {
        let cmd = |name: &str| json!({ "type": "command", "command": name });
        match self {
            Self::Play(None) => vec![cmd("play")],
            Self::Play(Some(uri)) => vec![json!({ "type": "command", "command": "play", "uri": uri })],
            Self::Pause => vec![cmd("pause")],
            Self::Next => vec![cmd("skip_next")],
            Self::Prev => vec![cmd("skip_prev")],
            Self::Seek(ms) => vec![json!({ "type": "command", "command": "seek", "position_ms": ms })],
            Self::Volume(v) => vec![json!({ "type": "command", "command": "set_volume", "volume": v })],
            Self::Shuffle(on) => vec![json!({ "type": "command", "command": "set_shuffle", "enabled": on })],
            Self::Repeat(mode) => {
                let r = |c: &str, on: bool| json!({ "type": "command", "command": c, "enabled": on });
                match mode.as_str() {
                    "track" => vec![r("set_repeat_context", false), r("set_repeat_track", true)],
                    "context" => vec![r("set_repeat_track", false), r("set_repeat_context", true)],
                    _ => vec![r("set_repeat_track", false), r("set_repeat_context", false)],
                }
            }
            Self::AddToQueue(uri) => vec![json!({ "type": "command", "command": "add_to_queue", "uri": uri })],
            Self::Activate => vec![cmd("activate")],
            Self::GetQueue => vec![json!({ "type": "command", "command": "get_queue", "limit": 50 })],
            Self::GetState => vec![cmd("get_state")],
        }
    }
}

/// Proceso de Soloist en marcha + canal de comandos.
pub struct Soloist {
    child: Child,
    commands: Sender<SoloistCommand>,
    started: Instant,
    /// Ha pedido la salida de audio para él solo.
    pub exclusive: bool,
    /// Esta versión sabe usar la salida en exclusiva.
    pub can_exclusive: bool,
}

pub fn data_dir() -> PathBuf {
    app_dir().join("soloist-data")
}

pub fn log_path() -> PathBuf {
    app_dir().join("soloist.log")
}

impl Soloist {
    /// Arranca soloist.exe y el hilo del WebSocket. Los eventos llegan por `events`;
    /// `on_event` se llama tras cada evento (para pedir a egui que repinte).
    pub fn start(
        exe: &str,
        api_key: &str,
        device_name: &str,
        normalization: &str,
        exclusive: bool,
        events: Sender<SoloistEvent>,
        on_event: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        let data = data_dir();
        let cache = app_dir().join("soloist-cache");
        std::fs::create_dir_all(&data)?;
        std::fs::create_dir_all(&cache)?;
        kill_leftover(&data);
        // Si quedó un ws.port de una ejecución anterior, lo borramos para no leer uno viejo.
        let _ = std::fs::remove_file(data.join("ws.port"));

        let log = std::fs::File::create(log_path())?;
        let mut cmd = Command::new(exe);
        cmd.arg("--device-name")
            .arg(device_name)
            .arg("--api-key")
            .arg(api_key)
            .arg("--data-dir")
            .arg(&data)
            .arg("--cache-dir")
            .arg(&cache)
            .arg("--ws")
            .arg("127.0.0.1:0")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log));
        // Las versiones antiguas no conocen estas opciones y se cerrarían al arrancar.
        let modern = version(exe).is_some_and(|v| v >= (2, 1));
        if normalization != "auto" && modern {
            cmd.arg("--volume-normalization").arg(normalization);
        }
        let exclusive = exclusive && modern;
        if exclusive {
            cmd.arg("--exclusive");
        }
        hide_window(&mut cmd);
        let child = cmd
            .spawn()
            .with_context(|| format!("No se pudo ejecutar {exe}"))?;

        let pid = child.id();
        let name = device_name.to_owned();
        let (tx, rx) = channel();
        std::thread::Builder::new().name("soloist-ws".into()).spawn(move || {
            let result = wait_port(&data.join("ws.port"), &rx).and_then(|port| {
                // Anunciamos Soloist en la red para que la app de Spotify lo encuentre al
                // emparejar. El anuncio dura lo que dure la conexión.
                let _mdns = Announcer::start(pid, port, &name);
                ws_loop(port, rx, &events, &on_event)
            });
            let reason = match result {
                Ok(()) => "Conexión con el reproductor cerrada".to_owned(),
                Err(e) => format!("Conexión con el reproductor perdida: {e}"),
            };
            let _ = events.send(SoloistEvent::Stopped(reason));
            on_event();
        })?;
        Ok(Self { child, commands: tx, started: Instant::now(), exclusive, can_exclusive: modern })
    }

    /// Se cerró nada más arrancar pidiendo la salida en exclusiva: seguramente fue por eso.
    pub fn exclusive_failed(&self, code: i32) -> bool {
        self.exclusive && code != 10 && self.started.elapsed() < Duration::from_secs(20)
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn sender(&self) -> Sender<SoloistCommand> {
        self.commands.clone()
    }

    pub fn send(&self, cmd: SoloistCommand) {
        let _ = self.commands.send(cmd);
    }

    /// `None` mientras el proceso siga vivo; si terminó, su código de salida
    /// (10 = esta versión de Soloist ha caducado).
    pub fn exit_code(&mut self) -> Option<i32> {
        match self.child.try_wait() {
            Ok(Some(s)) => Some(s.code().unwrap_or(-1)),
            _ => None,
        }
    }
}

impl Drop for Soloist {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Espera a que Soloist escriba el puerto de su WebSocket.
fn wait_port(file: &std::path::Path, commands: &Receiver<SoloistCommand>) -> Result<u16> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Some(p) = std::fs::read_to_string(file).ok().and_then(|s| s.trim().parse().ok()) {
            return Ok(p);
        }
        if let Err(TryRecvError::Disconnected) = commands.try_recv() {
            return Err(anyhow!("detenido"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(anyhow!("no respondió en 20 s"))
}

pub fn hide_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Si MicroMusic se cerró de golpe, su Soloist puede seguir vivo y bloquear el nuevo.
/// Solo se cierra si el PID apuntado sigue siendo un soloist.exe.
fn kill_leftover(data: &std::path::Path) {
    let Some(pid) = std::fs::read_to_string(data.join("soloist.pid")).ok().and_then(|s| s.trim().parse::<u32>().ok())
    else {
        return;
    };
    let mut cmd = Command::new(crate::updater::system32("taskkill.exe"));
    cmd.args(["/F", "/FI", &format!("PID eq {pid}"), "/FI", "IMAGENAME eq soloist.exe"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_window(&mut cmd);
    let _ = cmd.status();
}

/// (mayor, menor) de un soloist.exe, según `--version`.
pub fn version(exe: &str) -> Option<(u32, u32)> {
    let mut cmd = Command::new(exe);
    cmd.arg("--version").stdin(Stdio::null());
    hide_window(&mut cmd);
    let out = cmd.output().ok()?;
    parse_version(&String::from_utf8_lossy(&out.stdout)).or_else(|| parse_version(&String::from_utf8_lossy(&out.stderr)))
}

fn parse_version(text: &str) -> Option<(u32, u32)> {
    text.split_whitespace().find_map(|w| {
        let mut n = w.trim_start_matches('v').split('.');
        Some((n.next()?.parse().ok()?, n.next()?.parse().ok()?))
    })
}

/// Días que le quedan a la versión en marcha, según su propio registro.
pub fn days_left() -> Option<u32> {
    parse_days_left(&std::fs::read_to_string(log_path()).ok()?)
}

fn parse_days_left(log: &str) -> Option<u32> {
    let rest = log.split("client expires in ").nth(1)?;
    rest.split_whitespace().next()?.parse().ok()
}

fn ws_loop(
    port: u16,
    commands: Receiver<SoloistCommand>,
    events: &Sender<SoloistEvent>,
    on_event: &dyn Fn(),
) -> Result<()> {
    let stream = TcpStream::connect(("127.0.0.1", port))?;
    let (mut ws, _) = tungstenite::client(format!("ws://127.0.0.1:{port}"), stream)
        .map_err(|e| anyhow!("handshake WebSocket: {e}"))?;
    // Con un timeout de lectura corto podemos alternar entre leer eventos y enviar comandos
    // desde un único hilo.
    ws.get_mut().set_read_timeout(Some(Duration::from_millis(50)))?;

    let emit = |e: SoloistEvent| {
        let _ = events.send(e);
        on_event();
    };
    emit(SoloistEvent::Connected);

    loop {
        // 1) Enviar los comandos pendientes.
        loop {
            match commands.try_recv() {
                Ok(cmd) => {
                    for msg in cmd.to_json() {
                        ws.send(tungstenite::Message::text(msg.to_string()))?;
                    }
                }
                Err(TryRecvError::Empty) => break,
                // La interfaz soltó el `Soloist`: cerramos.
                Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    return Ok(());
                }
            }
        }

        // 2) Leer un mensaje (o salir por timeout).
        match ws.read() {
            Ok(tungstenite::Message::Text(text)) => {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    for e in parse_event(&v) {
                        emit(e);
                    }
                }
            }
            Ok(tungstenite::Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(tungstenite::Error::ConnectionClosed) => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
}

fn position_event(p: &Value) -> SoloistEvent {
    let pos = p["position_ms"].as_u64().unwrap_or(0);
    let ts = p["timestamp_ms"].as_u64().unwrap_or(0);
    let speed = p["speed"].as_f64().unwrap_or(0.0);
    // La posición viene anclada a un instante del servidor; la llevamos a "ahora".
    let elapsed = now_millis().saturating_sub(ts) as f64 * speed;
    SoloistEvent::Position {
        position_ms: pos + elapsed.max(0.0) as u64,
        advancing: speed > 0.0,
    }
}

fn options_event(o: &Value) -> SoloistEvent {
    SoloistEvent::Options {
        shuffle: o["shuffle"].as_bool().unwrap_or(false),
        repeat: o["repeat"].as_str().unwrap_or("off").to_owned(),
    }
}

fn parse_event(v: &Value) -> Vec<SoloistEvent> {
    match v["type"].as_str().unwrap_or("") {
        "auth_state" => vec![SoloistEvent::Auth {
            logged_in: v["logged_in"].as_bool().unwrap_or(false),
            is_active: v["is_active"].as_bool().unwrap_or(false),
        }],
        "playback_state" => {
            let mut out = vec![
                SoloistEvent::Track(Entity::from_json(&v["item"])),
                SoloistEvent::Context(Entity::from_json(&v["context"])),
                SoloistEvent::Status(v["status"].as_str().unwrap_or("idle").to_owned()),
                position_event(&v["position"]),
                options_event(&v["options"]),
            ];
            if let Some(vol) = v["volume"].as_u64() {
                out.push(SoloistEvent::Volume(vol.min(100) as u8));
            }
            if let Some(q) = v["audio_quality"]["tier"].as_str() {
                out.push(SoloistEvent::Quality(q.to_owned()));
            }
            out
        }
        "track_changed" => vec![SoloistEvent::Track(Entity::from_json(&v["item"]))],
        "context_changed" => vec![SoloistEvent::Context(Entity::from_json(&v["context"]))],
        "playback_changed" => vec![SoloistEvent::Status(v["status"].as_str().unwrap_or("idle").to_owned())],
        "position_sync" => vec![position_event(&v["position"])],
        "volume_changed" => vec![SoloistEvent::Volume(v["volume"].as_u64().unwrap_or(0).min(100) as u8)],
        "options_changed" => vec![options_event(&v["options"])],
        "device_changed" => vec![SoloistEvent::Auth {
            logged_in: true,
            is_active: v["is_active"].as_bool().unwrap_or(false),
        }],
        "queue_changed" => {
            let list = |k: &str| {
                v[k].as_array()
                    .map(|a| a.iter().map(|e| Entity::from_json(&e["item"])).collect())
                    .unwrap_or_default()
            };
            vec![SoloistEvent::Queue { previous: list("previous"), upcoming: list("upcoming") }]
        }
        "error" => vec![SoloistEvent::Error(v["message"].as_str().unwrap_or("error").to_owned())],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ejemplo copiado de la documentación oficial del WebSocket de Soloist.
    const PLAYBACK_STATE: &str = r#"{
      "type": "playback_state", "status": "playing",
      "item": { "uri": "spotify:track:2JRo0gjbX4GrCqBYdRohoo", "entity_type": "track",
        "decorations": {
          "identity": { "name": "My Song" },
          "visual_identity": { "cover": [ { "url": "https://i.scdn.co/image/x", "size": "large" } ] },
          "parent": { "entity": { "uri": "spotify:album:4aaw", "entity_type": "album",
                      "decorations": { "identity": { "name": "Album Name" } } } },
          "creators": [ { "entity": { "uri": "spotify:artist:1", "entity_type": "artist",
                          "decorations": { "identity": { "name": "Artist Name" } } } } ],
          "playback": { "duration_ms": 210000, "content_ratings": [] } } },
      "context": { "uri": "spotify:playlist:37i9", "entity_type": "playlist",
                   "decorations": { "identity": { "name": "Today's Top Hits" } } },
      "position": { "position_ms": 45000, "timestamp_ms": 0, "speed": 0.0 },
      "volume": 65, "is_active": true,
      "options": { "shuffle": true, "repeat": "context", "playback_speed": 1.0, "modes": {} }
    }"#;

    #[test]
    fn parses_playback_state() {
        let v: Value = serde_json::from_str(PLAYBACK_STATE).unwrap();
        let events = parse_event(&v);
        let track = events.iter().find_map(|e| match e {
            SoloistEvent::Track(t) => Some(t.clone()),
            _ => None,
        }).unwrap();
        assert_eq!(track.name, "My Song");
        assert_eq!(track.artists, "Artist Name");
        assert_eq!(track.album, "Album Name");
        assert_eq!(track.duration_ms, 210000);
        assert_eq!(track.cover.as_deref(), Some("https://i.scdn.co/image/x"));
        assert!(events.iter().any(|e| matches!(e, SoloistEvent::Volume(65))));
        assert!(events.iter().any(|e| matches!(e, SoloistEvent::Status(s) if s == "playing")));
        assert!(events.iter().any(|e| matches!(e, SoloistEvent::Options { shuffle: true, repeat } if repeat == "context")));
        // speed 0 ⇒ la posición no se extrapola.
        assert!(events.iter().any(|e| matches!(e, SoloistEvent::Position { position_ms: 45000, advancing: false })));
    }

    #[test]
    fn parses_queue_and_auth() {
        let q: Value = serde_json::from_str(r#"{"type":"queue_changed","previous":[],
            "upcoming":[{"uid":"a","source":"queue","item":{"uri":"spotify:track:n","entity_type":"track",
            "decorations":{"identity":{"name":"Next Song"}}}}]}"#).unwrap();
        match &parse_event(&q)[0] {
            SoloistEvent::Queue { upcoming, .. } => assert_eq!(upcoming[0].name, "Next Song"),
            other => panic!("{other:?}"),
        }
        let a: Value = serde_json::from_str(r#"{"type":"auth_state","logged_in":true,"is_active":false,"device_name":"X"}"#).unwrap();
        assert!(matches!(parse_event(&a)[0], SoloistEvent::Auth { logged_in: true, is_active: false }));
    }

    #[test]
    fn reads_version_and_expiry() {
        assert_eq!(parse_version("soloist 1.3.10.63 build 1794420147"), Some((1, 3)));
        assert_eq!(parse_version("soloist v2.1.0"), Some((2, 1)));
        assert_eq!(parse_days_left("x: soloist 1\n x: client expires in 67 days\n"), Some(67));
        assert_eq!(parse_days_left("nada"), None);
    }

    #[test]
    fn repeat_commands_follow_documented_order() {
        let msgs = SoloistCommand::Repeat("track".into()).to_json();
        assert_eq!(msgs[0]["command"], "set_repeat_context");
        assert_eq!(msgs[0]["enabled"], false);
        assert_eq!(msgs[1]["command"], "set_repeat_track");
        assert_eq!(msgs[1]["enabled"], true);
        let play = SoloistCommand::Play(Some("spotify:album:1".into())).to_json();
        assert_eq!(play[0]["uri"], "spotify:album:1");
    }
}
