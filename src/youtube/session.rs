//! La sesión de Google y las peticiones a YouTube Music.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB};
use windows::Win32::System::Memory::LocalFree;

pub const ORIGIN: &str = "https://music.youtube.com";
const FILE: &str = "google.bin";
const TIMEOUT: Duration = Duration::from_secs(20);

/// Lo que identifica al usuario ante Google. Vale como una contraseña: se guarda cifrado con
/// su cuenta de Windows y nunca se escribe en ningún registro.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
pub struct Session {
    cookies: Vec<(String, String)>,
    pub agent: String,
}

impl Session {
    pub fn new(cookies: Vec<(String, String)>, agent: String) -> Self {
        Self { cookies, agent }
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.cookies.iter().find(|c| c.0 == name).map(|c| c.1.as_str())
    }

    fn key(&self) -> Option<&str> {
        self.get("SAPISID").or_else(|| self.get("__Secure-3PAPISID"))
    }

    pub fn signed_in(&self) -> bool {
        self.key().is_some() && self.get("LOGIN_INFO").is_some()
    }

    fn header(&self) -> String {
        self.cookies.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
    }

    /// Google renueva las cookies según se usan; hay que quedarse con las nuevas.
    fn renew(&mut self, line: &str) -> bool {
        let mut parts = line.split(';').map(str::trim);
        let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else { return false };
        let ours = parts.any(|p| p.eq_ignore_ascii_case("domain=.youtube.com"));
        if !ours || value.is_empty() || value == "EXPIRED" || self.get(name) == Some(value) {
            return false;
        }
        match self.cookies.iter_mut().find(|c| c.0 == name) {
            Some(c) => c.1 = value.to_owned(),
            None => self.cookies.push((name.to_owned(), value.to_owned())),
        }
        true
    }

    pub fn load() -> Option<Self> {
        let data = std::fs::read(crate::config::app_dir().join(FILE)).ok()?;
        serde_json::from_slice(&crypt(&data, false)?).ok().filter(Self::signed_in)
    }

    pub fn save(&self) -> Result<()> {
        let data = crypt(&serde_json::to_vec(self)?, true).context("Windows no pudo cifrar la sesión")?;
        Ok(std::fs::write(crate::config::app_dir().join(FILE), data)?)
    }

    pub fn delete() {
        crate::config::remove_data(FILE);
    }
}

/// Cifra o descifra con la cuenta de Windows del usuario (DPAPI).
fn crypt(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let ok = match protect {
            true => CryptProtectData(&input, None, None, None, None, 0, &mut out),
            false => CryptUnprotectData(&input, None, None, None, None, 0, &mut out),
        };
        if !ok.as_bool() {
            return None;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(out.pbData as isize);
        Some(v)
    }
}

/// `SAPISIDHASH`: la firma con la que la web demuestra que tiene la sesión.
fn signature(key: &str, now: u64) -> String {
    let hash = Sha1::digest(format!("{now} {key} {ORIGIN}"));
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("SAPISIDHASH {now}_{hex}")
}

/// Lo que la web lleva escrito dentro y hace falta para hablar con ella.
#[derive(Clone, Debug, Default)]
pub struct Site {
    pub version: String,
    pub visitor: String,
    /// Dirección del programa del reproductor.
    pub script: String,
    pub logged_in: bool,
}

/// El valor de `"clave":` en los ajustes de la página.
fn setting(page: &str, key: &str) -> Option<Value> {
    let at = page.find(&format!("\"{key}\":"))? + key.len() + 3;
    serde_json::Deserializer::from_str(&page[at..]).into_iter::<Value>().next()?.ok()
}

impl Site {
    fn read(page: &str) -> Result<Self> {
        let text = |k| setting(page, k).and_then(|v| v.as_str().map(str::to_owned));
        Ok(Self {
            version: text("INNERTUBE_CLIENT_VERSION").ok_or_else(|| anyhow!("YouTube Music cambió su web (falta la versión)"))?,
            visitor: text("VISITOR_DATA").unwrap_or_default(),
            script: text("PLAYER_JS_URL").or_else(|| text("jsUrl")).ok_or_else(|| anyhow!("YouTube Music cambió su web (falta el reproductor)"))?,
            logged_in: setting(page, "LOGGED_IN") == Some(Value::Bool(true)),
        })
    }
}

/// No hay respuesta: puede que en un momento sí.
#[derive(Debug)]
pub struct Offline(pub String);

impl std::fmt::Display for Offline {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Offline {}

/// Los errores de sesión cerrada empiezan así: la interfaz pide entrar de nuevo.
pub const EXPIRED: &str = "Google cerró la sesión";

#[derive(Clone)]
pub struct Client {
    pub agent: ureq::Agent,
    session: Arc<Mutex<Session>>,
    pub site: Site,
}

impl Client {
    pub fn connect(session: Session) -> Result<Self> {
        let agent = ureq::AgentBuilder::new().timeout(TIMEOUT).user_agent(&session.agent).build();
        let mut c = Self { agent, session: Arc::new(Mutex::new(session)), site: Site::default() };
        let page = c.finish(c.agent.get(&format!("{ORIGIN}/")).set("Cookie", &c.cookie()).call())?.into_string()?;
        c.site = Site::read(&page)?;
        if !c.site.logged_in {
            bail!("{EXPIRED}. Vuelve a entrar.");
        }
        Ok(c)
    }

    /// La sesión con las cookies ya renovadas.
    pub fn session(&self) -> Session {
        self.lock().clone()
    }

    /// Apunta en el historial que se está escuchando, como hace la web.
    pub fn report(&self, url: &str) -> Result<()> {
        let mut u = url::Url::parse(url)?;
        if !ours(url) {
            bail!("dirección inesperada");
        }
        const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";
        let id: String = (0..16).map(|_| LETTERS[rand::random::<usize>() % LETTERS.len()] as char).collect();
        u.query_pairs_mut().append_pair("ver", "2").append_pair("c", "WEB_REMIX").append_pair("cpn", &id);
        self.finish(self.agent.get(u.as_str()).set("Cookie", &self.cookie()).set("Origin", ORIGIN).call()).map(drop)
    }

    fn cookie(&self) -> String {
        self.lock().header()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn finish(&self, r: Result<ureq::Response, ureq::Error>) -> Result<ureq::Response> {
        let r = match r {
            Ok(r) => r,
            Err(ureq::Error::Status(401, _)) => bail!("{EXPIRED}. Vuelve a entrar."),
            Err(ureq::Error::Status(code @ (429 | 500..), _)) => return Err(Offline(format!("YouTube Music tiene problemas ahora mismo (error {code}). Prueba en un rato.")).into()),
            Err(ureq::Error::Status(code, _)) => bail!("YouTube Music respondió con el error {code}"),
            Err(ureq::Error::Transport(_)) => return Err(Offline("No hay respuesta de YouTube Music. Comprueba tu conexión a internet y vuelve a intentarlo.".into()).into()),
        };
        let mut s = self.lock();
        let lines = r.all("set-cookie");
        if lines.into_iter().fold(false, |changed, l| s.renew(l) || changed) {
            let _ = s.save();
        }
        drop(s);
        Ok(r)
    }

    pub fn post(&self, endpoint: &str, mut body: Value) -> Result<Value> {
        body["context"] = json!({
            "client": { "clientName": "WEB_REMIX", "clientVersion": self.site.version, "hl": "es", "gl": "US", "visitorData": self.site.visitor },
            "user": {},
        });
        let auth = signature(self.lock().key().unwrap_or_default(), crate::config::now_secs());
        let r = self
            .agent
            .post(&format!("{ORIGIN}/youtubei/v1/{endpoint}?prettyPrint=false"))
            .set("Cookie", &self.cookie())
            .set("Authorization", &auth)
            .set("Origin", ORIGIN)
            .set("X-Origin", ORIGIN)
            .set("X-Goog-AuthUser", "0")
            .set("X-Goog-Visitor-Id", &self.site.visitor)
            .set("X-Youtube-Client-Name", "67")
            .set("X-Youtube-Client-Version", &self.site.version)
            .send_json(body);
        super::parse::read(self.finish(r)?.into_reader())
    }

    /// Sube la portada de una playlist, en los dos pasos de la web: pedir dónde y mandarla.
    /// Devuelve el código con el que luego se le pone.
    pub fn upload_cover(&self, playlist: &str, jpeg: &[u8]) -> Result<String> {
        let ask = |url: &str, command: &str| {
            self.agent
                .post(url)
                .set("Cookie", &self.cookie())
                .set("Authorization", &signature(self.lock().key().unwrap_or_default(), crate::config::now_secs()))
                .set("Origin", ORIGIN)
                .set("Referer", &format!("{ORIGIN}/playlist?list={playlist}"))
                .set("X-Goog-AuthUser", "0")
                .set("Content-Type", "application/x-www-form-urlencoded;charset=utf-8")
                .set("X-Goog-Upload-Command", command)
        };
        let start = ask(&format!("{ORIGIN}/playlist_image_upload/playlist_custom_thumbnail"), "start")
            .set("X-Goog-Upload-Protocol", "resumable")
            .set("X-Goog-Upload-Header-Content-Length", &jpeg.len().to_string());
        let start = self.finish(start.send_bytes(&[]))?;
        let to = start.header("X-Goog-Upload-URL").context("YouTube Music no aceptó la imagen")?;
        // Lleva la sesión: solo puede ir a YouTube.
        if !ours(to) {
            bail!("dirección inesperada");
        }
        let sent = self.finish(ask(to, "upload, finalize").set("X-Goog-Upload-Offset", "0").send_bytes(jpeg))?;
        let v: Value = serde_json::from_str(&sent.into_string()?).context("YouTube Music no aceptó la imagen")?;
        Ok(v["encryptedBlobId"].as_str().context("YouTube Music no aceptó la imagen")?.to_owned())
    }
}

/// ¿Es una dirección segura de YouTube?
fn ours(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some_and(|h| h.ends_with(".youtube.com")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session::new(vec![("SAPISID".into(), "a/b".into()), ("LOGIN_INFO".into(), "x".into())], "UA".into())
    }

    #[test]
    fn keeps_renewed_cookies() {
        let mut s = session();
        assert!(s.renew("SIDCC=nuevo; expires=Wed; path=/; domain=.youtube.com; priority=high"));
        assert!(!s.renew("SIDCC=nuevo; domain=.youtube.com"), "igual que antes");
        assert!(!s.renew("SAPISID=; domain=.youtube.com"), "un borrado no cuenta");
        assert!(!s.renew("SAPISID=z; domain=.google.com"), "otro sitio");
        assert_eq!(s.header(), "SAPISID=a/b; LOGIN_INFO=x; SIDCC=nuevo");
    }

    #[test]
    fn encrypts_for_this_user() {
        let hidden = crypt(b"secreto", true).unwrap();
        assert!(!hidden.windows(7).any(|w| w == b"secreto"));
        assert_eq!(crypt(&hidden, false).unwrap(), b"secreto");
    }

    #[test]
    fn only_talks_to_youtube() {
        assert!(ours("https://music.youtube.com/playlist_image_upload/x?upload_id=1"));
        for bad in ["http://music.youtube.com/", "https://youtube.com.example.org/", "https://example.org/.youtube.com", "nada"] {
            assert!(!ours(bad), "{bad}");
        }
    }

    #[test]
    fn signs_like_the_web() {
        let s = signature("a/b", 1_700_000_000);
        assert!(s.starts_with("SAPISIDHASH 1700000000_") && s.len() == 23 + 40);
    }

    #[test]
    fn reads_the_page() {
        let s = Site::read(r#"ytcfg.set({"LOGGED_IN":true,"INNERTUBE_CLIENT_VERSION":"1.2","VISITOR_DATA":"v\u003d","PLAYER_JS_URL":"\/s\/player\/x\/base.js"});"#).unwrap();
        assert_eq!((s.version.as_str(), s.visitor.as_str(), s.script.as_str(), s.logged_in), ("1.2", "v=", "/s/player/x/base.js", true));
        assert!(Site::read("<html>").is_err());
    }
}
