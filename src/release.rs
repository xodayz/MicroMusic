//! Versiones nuevas de MicroMusic: pregunta a GitHub, descarga el instalador y lo ejecuta.
//!
//! Solo se abre un instalador que venga de las publicaciones de este repositorio y cuya
//! huella SHA-256 coincida con la que da GitHub. La consulta no envía ningún dato personal.

use crate::config::app_dir;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/xodayz/MicroMusic/releases/latest";
const DOWNLOADS: &str = "https://github.com/xodayz/MicroMusic/releases/download/";
const INSTALLER: &str = "MicroMusic-Instalador.exe";
const MAX_BYTES: u64 = 100 * 1024 * 1024;

/// Una versión publicada más nueva que esta.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub news: Vec<String>,
    pub page: String,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Published {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
    browser_download_url: String,
}

/// (dirección a consultar, principio obligatorio de la descarga, versión actual)
fn source() -> (String, String, String) {
    #[cfg(feature = "pruebas")]
    if let (Ok(base), Ok(v)) = (std::env::var("MICROMUSIC_GITHUB"), std::env::var("MICROMUSIC_VERSION")) {
        return (format!("{base}/latest"), format!("{base}/"), v);
    }
    (LATEST.into(), DOWNLOADS.into(), env!("CARGO_PKG_VERSION").into())
}

pub fn current() -> String {
    source().2
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .user_agent("MicroMusic")
        .build()
}

pub fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let mut p = v.trim().trim_start_matches('v').split('.').map(|n| n.parse().ok());
    let r = (p.next()??, p.next()??, p.next()??);
    p.next().is_none().then_some(r)
}

/// ¿Hay algo más nuevo que esta versión?
pub fn check() -> Result<Option<Release>> {
    let (latest, downloads, current) = source();
    let body = agent().get(&latest).call().context("No se pudo consultar GitHub")?.into_string()?;
    newer(&body, &downloads, &current)
}

fn newer(json: &str, downloads: &str, current: &str) -> Result<Option<Release>> {
    let p: Published = serde_json::from_str(json)?;
    let (new, old) = (parse_version(&p.tag_name).context("Versión ilegible")?, parse_version(current).context("Versión ilegible")?);
    if new <= old {
        return Ok(None);
    }
    let a = p.assets.into_iter().find(|a| a.name == INSTALLER).context("La versión nueva aún no tiene instalador")?;
    if !a.browser_download_url.starts_with(downloads) {
        bail!("La descarga no viene del sitio esperado");
    }
    let sha256 = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).context("La versión nueva no trae huella")?;
    Ok(Some(Release {
        version: format!("{}.{}.{}", new.0, new.1, new.2),
        news: news(p.body.as_deref().unwrap_or("")),
        page: p.html_url,
        url: a.browser_download_url,
        size: a.size,
        sha256: sha256.to_lowercase(),
    }))
}

/// Puntos que siguen a la línea "Novedades…" de las notas de la versión.
fn news(body: &str) -> Vec<String> {
    body.lines()
        .map(str::trim)
        .skip_while(|l| !l.trim_start_matches(['#', '*', ' ']).starts_with("Novedades"))
        .skip(1)
        .filter_map(|l| l.strip_prefix("- ").or(l.strip_prefix("* ")))
        .map(|l| l.replace("**", "").replace('`', "").chars().take(160).collect())
        .take(6)
        .collect()
}

fn dir() -> PathBuf {
    app_dir().join("actualizacion")
}

/// Borra el instalador de una actualización anterior.
pub fn clean() {
    let _ = std::fs::remove_dir_all(dir());
}

/// Descarga y comprueba el instalador. `progress` va de 0 a 1000.
pub fn download(r: &Release, progress: &AtomicU32) -> Result<PathBuf> {
    let mut result = try_download(r, progress);
    for wait in [2, 5] {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(wait));
        result = try_download(r, progress);
    }
    result
}

fn try_download(r: &Release, progress: &AtomicU32) -> Result<PathBuf> {
    progress.store(0, Ordering::Relaxed);
    std::fs::create_dir_all(dir())?;
    let path = dir().join(INSTALLER);
    let resp = agent().get(&r.url).call().context("No se pudo descargar. Comprueba tu conexión a internet.")?;
    let mut body = resp.into_reader().take(MAX_BYTES);
    let mut file = std::fs::File::create(&path)?;
    let (mut hash, mut buf, mut done) = (Sha256::new(), vec![0; 64 * 1024], 0u64);
    loop {
        let n = body.read(&mut buf).context("La descarga se cortó. Comprueba tu conexión a internet.")?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        done += n as u64;
        progress.store((done * 1000 / r.size.max(1)).min(1000) as u32, Ordering::Relaxed);
    }
    drop(file);
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if done != r.size || got != r.sha256 {
        let _ = std::fs::remove_file(&path);
        bail!("La descarga llegó dañada y no se ha instalado.");
    }
    Ok(path)
}

/// ¿Esta copia la puso el instalador? Si no (compilada a mano), se actualiza a mano.
pub fn installed() -> bool {
    std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("unins000.exe").is_file())).unwrap_or(false)
}

/// Abre el instalador, que cierra esta app, la sustituye y la vuelve a abrir.
pub fn launch(installer: &Path) -> Result<()> {
    Command::new(installer).args(["/SILENT", "/NORESTART", "/ABRIR=1"]).spawn().context("No se pudo abrir el instalador")?;
    Ok(())
}

#[cfg(test)]
pub fn example() -> Release {
    Release { version: "9.0.0".into(), news: vec!["Una cosa".into()], page: String::new(), url: String::new(), size: 1, sha256: String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(tag: &str, url: &str, digest: &str) -> String {
        format!(
            r###"{{"tag_name":"{tag}","html_url":"https://github.com/x","body":"Texto\r\n- no sale\r\n\r\nNovedades de la 0.4.0:\r\n- Una **cosa**\r\n- Otra","assets":[
            {{"name":"otro.zip","size":1,"browser_download_url":"x"}},
            {{"name":"{INSTALLER}","size":5,"digest":{digest},"browser_download_url":"{url}"}}]}}"###
        )
    }

    #[test]
    fn detects_newer_versions() {
        let url = format!("{DOWNLOADS}v0.4.0/{INSTALLER}");
        let j = |tag: &str| json(tag, &url, "\"sha256:AB\"");
        let r = newer(&j("v0.4.0"), DOWNLOADS, "0.3.9").unwrap().unwrap();
        assert_eq!((r.version.as_str(), r.sha256.as_str()), ("0.4.0", "ab"));
        assert_eq!(r.news, ["Una cosa", "Otra"]);
        assert!(newer(&j("v0.10.0"), DOWNLOADS, "0.9.0").unwrap().is_some());
        assert!(newer(&j("v0.4.0"), DOWNLOADS, "0.4.0").unwrap().is_none());
        assert!(newer(&j("v0.4.0"), DOWNLOADS, "0.5.0").unwrap().is_none());
        assert!(newer(&j("beta"), DOWNLOADS, "0.5.0").is_err());
    }

    #[test]
    fn rejects_untrusted_downloads() {
        let other = "https://github.com/otro/MicroMusic/releases/download/v9.0.0/MicroMusic-Instalador.exe";
        assert!(newer(&json("v9.0.0", other, "\"sha256:ab\""), DOWNLOADS, "0.1.0").is_err());
        let good = format!("{DOWNLOADS}v9.0.0/{INSTALLER}");
        assert!(newer(&json("v9.0.0", &good, "null"), DOWNLOADS, "0.1.0").is_err());
    }
}
