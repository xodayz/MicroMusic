//! De una canción a la dirección de su sonido.

use super::session::{Client, ORIGIN};
use super::solver::Script;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::sync::Mutex;

/// AAC a 256 kbps: solo lo reciben las cuentas Premium.
const PREMIUM_ITAG: u64 = 141;
const AAC_ITAG: u64 = 140;

#[derive(Clone, Debug)]
#[cfg_attr(not(feature = "pruebas"), allow(dead_code))]
pub struct Stream {
    pub url: String,
    pub size: u64,
    pub kbps: u32,
    pub itag: u64,
    /// Lo que dura de verdad; la ficha de la canción lo redondea a segundos.
    pub length_ms: Option<u64>,
    /// Volumen por el que multiplicarla para que suene como las demás.
    pub gain: f32,
    /// Adónde avisar de que se escuchó.
    pub report: Option<String>,
}

/// El programa del reproductor web que toca ahora.
struct Ready {
    path: String,
    script: Script,
    /// Fecha que identifica su manera de firmar.
    stamp: u64,
}

#[derive(Default)]
pub struct Player {
    ready: Mutex<Option<Ready>>,
}

impl Player {
    /// Prepara el reproductor para que la primera canción no espere.
    pub fn warm_up(&self, client: &Client) -> Result<()> {
        self.with_script(client, |_| Ok(()))
    }

    fn with_script<T>(&self, client: &Client, f: impl FnOnce(&Ready) -> Result<T>) -> Result<T> {
        let mut slot = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        let path = &client.site.script;
        if slot.as_ref().is_none_or(|r| r.path != *path) {
            *slot = Some(load(client, path)?);
        }
        f(slot.as_ref().expect("se acaba de cargar"))
    }

    pub fn resolve(&self, client: &Client, id: &str) -> Result<Stream> {
        self.with_script(client, |ready| {
            let answer = client.post(
                "player",
                json!({
                    "videoId": id,
                    "contentCheckOk": true,
                    "racyCheckOk": true,
                    "playbackContext": { "contentPlaybackContext": { "signatureTimestamp": ready.stamp, "html5Preference": "HTML5_PREF_WANTS" } },
                }),
            )?;
            let found = pick(&answer)?;
            let solved = ready.script.solve(found.n.as_deref(), found.sig.as_deref())?;
            let mut s = finish(found, &solved)?;
            s.gain = evenness(&answer);
            s.report = answer["playbackTracking"]["videostatsPlaybackUrl"]["baseUrl"].as_str().map(str::to_owned);
            Ok(s)
        })
    }
}

fn load(client: &Client, path: &str) -> Result<Ready> {
    if !path.starts_with("/s/player/") {
        bail!("YouTube Music cambió su web (reproductor)");
    }
    let (file, name) = (crate::config::app_dir().join("youtube-reproductor.js"), format!("//{path}|"));
    let saved = std::fs::read_to_string(&file).ok();
    if let Some((stamp, code)) = saved.as_deref().and_then(|s| s.strip_prefix(&name)).and_then(|s| s.split_once('\n')) {
        if let Ok(stamp) = stamp.parse() {
            return Ok(Ready { path: path.to_owned(), script: Script::restore(code.to_owned()), stamp });
        }
    }
    let code = client.agent.get(&format!("{ORIGIN}{path}")).call()?.into_reader();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::Read::take(code, 16 << 20), &mut text)?;
    let stamp = stamp(&text).ok_or_else(|| anyhow!("YouTube cambió su reproductor (fecha)"))?;
    let script = Script::prepare(&text)?;
    let _ = std::fs::write(&file, format!("{name}{stamp}\n{}", script.as_str()));
    Ok(Ready { path: path.to_owned(), script, stamp })
}

/// `signatureTimestamp:20123` dentro del programa.
fn stamp(code: &str) -> Option<u64> {
    ["signatureTimestamp:", "sts:"].iter().find_map(|k| {
        code.match_indices(k).find_map(|(i, _)| {
            let digits: String = code[i + k.len()..].chars().take_while(char::is_ascii_digit).collect();
            (digits.len() == 5).then(|| digits.parse().ok())?
        })
    })
}

struct Found {
    url: url::Url,
    n: Option<String>,
    sig: Option<String>,
    /// Nombre con el que se manda la firma.
    slot: String,
    size: u64,
    kbps: u32,
    length_ms: Option<u64>,
    itag: u64,
}

fn pick(answer: &Value) -> Result<Found> {
    let status = &answer["playabilityStatus"];
    if status["status"] != "OK" {
        bail!("YouTube Music no deja reproducirla: {}", status["reason"].as_str().unwrap_or("sin motivo"));
    }
    let formats: Vec<&Value> = answer["streamingData"]["adaptiveFormats"].as_array().into_iter().flatten().collect();
    let by = |itag: u64| formats.iter().find(|f| f["itag"] == itag && (f["url"].is_string() || f["signatureCipher"].is_string()));
    // Sin Premium sonarían anuncios en la web: no se ofrece una forma de saltárselos.
    let f = match by(PREMIUM_ITAG) {
        Some(f) => f,
        None if has_ads(answer) => bail!("YouTube Music en MicroMusic necesita una cuenta Premium"),
        None => by(AAC_ITAG).ok_or_else(|| anyhow!("YouTube Music no ofrece esta canción en un formato conocido"))?,
    };
    let (address, sig, slot) = match f["signatureCipher"].as_str() {
        Some(c) => {
            let get = |k: &str| url::form_urlencoded::parse(c.as_bytes()).find(|p| p.0 == k).map(|p| p.1.into_owned());
            (get("url"), get("s"), get("sp").unwrap_or_else(|| "signature".into()))
        }
        None => (f["url"].as_str().map(str::to_owned), None, String::new()),
    };
    let url = url::Url::parse(&address.ok_or_else(|| anyhow!("YouTube Music no dio la dirección del sonido"))?)?;
    if url.scheme() != "https" || !url.host_str().is_some_and(|h| h.ends_with(".googlevideo.com")) {
        bail!("YouTube Music dio una dirección inesperada");
    }
    Ok(Found {
        n: url.query_pairs().find(|p| p.0 == "n").map(|p| p.1.into_owned()),
        url,
        sig,
        slot,
        size: f["contentLength"].as_str().and_then(|s| s.parse().ok()).ok_or_else(|| anyhow!("YouTube Music no dijo cuánto ocupa la canción"))?,
        kbps: (f["bitrate"].as_u64().unwrap_or(0) / 1000) as u32,
        length_ms: f["approxDurationMs"].as_str().and_then(|s| s.parse().ok()).filter(|ms| *ms > 0),
        itag: f["itag"].as_u64().unwrap_or(0),
    })
}

fn has_ads(answer: &Value) -> bool {
    ["adPlacements", "playerAds", "adSlots"].iter().any(|k| answer[k].as_array().is_some_and(|a| !a.is_empty()))
}

fn finish(f: Found, solved: &super::solver::Solved) -> Result<Stream> {
    let missing = || anyhow!("YouTube cambió su reproductor (valor sin resolver)");
    let mut pairs: Vec<(String, String)> = f.url.query_pairs().into_owned().collect();
    if let Some(n) = &f.n {
        let to = solved.n.get(n).ok_or_else(missing)?;
        pairs.iter_mut().filter(|p| p.0 == "n").for_each(|p| p.1 = to.clone());
    }
    if let Some(s) = &f.sig {
        pairs.push((f.slot, solved.sig.get(s).ok_or_else(missing)?.clone()));
    }
    let mut url = f.url;
    url.query_pairs_mut().clear().extend_pairs(pairs);
    Ok(Stream { url: url.into(), size: f.size, kbps: f.kbps, itag: f.itag, length_ms: f.length_ms, gain: 1.0, report: None })
}

/// Sonoridad a la que Spotify deja todas las canciones (LUFS).
const LEVEL: f64 = -14.0;
/// La de una canción cualquiera, si YouTube no la dice.
const USUAL: f64 = -9.5;

/// Lo que hay que subir o bajar esta para que suene como las de Spotify.
fn evenness(answer: &Value) -> f32 {
    let audio = &answer["playerConfig"]["audioConfig"];
    let relative = || Some(audio["loudnessDb"].as_f64()? + audio["loudnessTargetLkfs"].as_f64()?);
    let loud = audio["trackAbsoluteLoudnessLkfs"].as_f64().or_else(relative).unwrap_or(USUAL);
    10f64.powf((LEVEL - loud).clamp(-20.0, 12.0) / 20.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::solver::Solved;

    fn answer(itag: u64, ads: bool) -> Value {
        json!({
            "playabilityStatus": { "status": "OK" },
            "adPlacements": if ads { json!([1]) } else { json!([]) },
            "streamingData": { "adaptiveFormats": [{ "itag": itag, "bitrate": 256000, "contentLength": "1000", "approxDurationMs": "8023",
                "signatureCipher": "s=ab%3D&sp=sig&url=https%3A%2F%2Fr1.googlevideo.com%2Fvideoplayback%3Fn%3Dviejo%26id%3D7" }] }
        })
    }

    #[test]
    fn signs_the_address() {
        let f = pick(&answer(141, false)).unwrap();
        assert_eq!((f.n.as_deref(), f.sig.as_deref()), (Some("viejo"), Some("ab=")));
        let solved = Solved { n: [("viejo".into(), "nuevo".into())].into(), sig: [("ab=".into(), "ba=".into())].into() };
        let s = finish(f, &solved).unwrap();
        assert_eq!(s.url, "https://r1.googlevideo.com/videoplayback?n=nuevo&id=7&sig=ba%3D");
        assert_eq!((s.size, s.kbps, s.length_ms), (1000, 256, Some(8023)));
    }

    #[test]
    fn every_song_ends_as_loud_as_spotify() {
        let at = |audio: Value| 20.0 * evenness(&json!({ "playerConfig": { "audioConfig": audio } })).log10();
        assert!((at(json!({ "trackAbsoluteLoudnessLkfs": -9.51 })) + 4.49).abs() < 0.01);
        assert!((at(json!({ "loudnessDb": -11.46, "loudnessTargetLkfs": -7 })) - 4.46).abs() < 0.01, "las flojas suben");
        assert!((at(json!({})) + 4.5).abs() < 0.01);
    }

    #[test]
    fn only_premium() {
        assert!(pick(&answer(140, true)).err().unwrap().to_string().contains("Premium"));
        assert_eq!(pick(&answer(140, false)).unwrap().itag, 140);
    }

    #[test]
    fn rejects_other_hosts() {
        let mut a = answer(141, false);
        a["streamingData"]["adaptiveFormats"][0] = json!({ "itag": 141, "contentLength": "9", "url": "https://ejemplo.com/x" });
        assert!(pick(&a).is_err());
    }

    #[test]
    fn finds_the_stamp() {
        assert_eq!(stamp("a={signatureTimestamp:20812,b:1}"), Some(20812));
        assert_eq!(stamp("sts:1"), None);
    }
}
