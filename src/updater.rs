//! Mantiene Spotify Soloist al día sin intervención del usuario.
//!
//! Cada versión de Soloist caduca a los 90 días. Spotify publica siempre la última en la
//! misma dirección, así que MicroMusic la descarga de su servidor oficial en este PC,
//! comprueba que la firma digital sea de Spotify AB y sustituye la anterior.
//! La API key y el emparejamiento se conservan.

use crate::config::app_dir;
use crate::soloist::hide_window;
use anyhow::{bail, Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const URL: &str = "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip";
const MAX_BYTES: u64 = 100 * 1024 * 1024;

fn dir() -> PathBuf {
    app_dir().join("soloist-bin")
}

/// Dónde queda instalada la versión que gestiona MicroMusic.
pub fn installed_exe() -> PathBuf {
    dir().join("soloist.exe")
}

/// Busca un soloist.exe ya existente si la ruta guardada no sirve.
pub fn locate(configured: &str) -> Option<String> {
    let mut candidates = vec![PathBuf::from(configured.trim()), installed_exe()];
    for var in ["ProgramFiles", "LOCALAPPDATA", "USERPROFILE"] {
        if crate::config::custom_dir().is_some() {
            break; // perfil de pruebas: solo su propia carpeta
        }
        if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
            candidates.push(base.join("soloist").join("soloist.exe"));
            candidates.push(base.join("Downloads").join("soloist").join("soloist.exe"));
        }
    }
    candidates.into_iter().find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

/// Instala el reproductor si no hay ninguno. Lo llama el instalador con `--instalar-reproductor`.
pub fn ensure_installed() -> Result<()> {
    let mut config = crate::config::Config::load();
    let path = match locate(&config.soloist_path) {
        Some(p) => p,
        None => install(&download()?)?.to_string_lossy().into_owned(),
    };
    if config.soloist_path != path {
        config.soloist_path = path;
        config.save();
    }
    Ok(())
}

/// Descarga y verifica la última versión, con un par de reintentos si falla la red.
pub fn download() -> Result<PathBuf> {
    let mut result = try_download();
    for wait in [2, 5] {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(wait));
        result = try_download();
    }
    result
}

/// Un intento. Devuelve el exe nuevo, aún sin instalar.
fn try_download() -> Result<PathBuf> {
    let staging = dir().join("nuevo");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let zip = staging.join("soloist.zip");

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();
    let resp = agent.get(URL).call().context("No se pudo descargar Soloist")?;
    let expected: Option<u64> = resp.header("Content-Length").and_then(|v| v.parse().ok());
    let mut file = std::fs::File::create(&zip)?;
    let n = std::io::copy(&mut resp.into_reader().take(MAX_BYTES), &mut file)?;
    drop(file);
    if expected.is_some_and(|e| e != n) {
        bail!("La descarga de Soloist se cortó");
    }
    let exe = extract(&zip, &staging)?;
    verify_signature(&exe)?;
    Ok(exe)
}

/// Sustituye la versión instalada. Soloist tiene que estar parado.
pub fn install(new_exe: &Path) -> Result<PathBuf> {
    let target = installed_exe();
    // El proceso anterior puede tardar un instante en soltar el archivo.
    for _ in 0..20 {
        if !target.exists() || std::fs::remove_file(&target).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    std::fs::rename(new_exe, &target).context("No se pudo sustituir soloist.exe")?;
    let _ = std::fs::remove_dir_all(dir().join("nuevo"));
    Ok(target)
}

/// Ruta completa de una herramienta de Windows, para no ejecutar otra con el mismo nombre.
pub fn system32(exe: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join("System32").join(exe)
}

/// Descomprime con el `tar` que trae Windows 10/11 y localiza soloist.exe.
fn extract(zip: &Path, into: &Path) -> Result<PathBuf> {
    let mut cmd = Command::new(system32("tar.exe"));
    cmd.arg("-xf").arg(zip).arg("-C").arg(into);
    hide_window(&mut cmd);
    if !cmd.status()?.success() {
        bail!("No se pudo descomprimir Soloist");
    }
    find_exe(into).context("El archivo descargado no contiene soloist.exe")
}

fn find_exe(dir: &Path) -> Option<PathBuf> {
    let entries: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    entries
        .iter()
        .find(|p| p.is_file() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("soloist.exe")))
        .cloned()
        .or_else(|| entries.iter().filter(|p| p.is_dir()).find_map(|p| find_exe(p)))
}

/// Exige una firma Authenticode válida de Spotify AB antes de ejecutar nada descargado.
fn verify_signature(exe: &Path) -> Result<()> {
    let mut cmd = Command::new(system32(r"WindowsPowerShell\v1.0\powershell.exe"));
    cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg("$s = Get-AuthenticodeSignature -LiteralPath $env:MM_EXE; \"$($s.Status)|$($s.SignerCertificate.Subject)\"")
        .env("MM_EXE", exe)
        // Evita que módulos de otra versión de PowerShell rompan el cmdlet.
        .env_remove("PSModulePath");
    hide_window(&mut cmd);
    let out = String::from_utf8_lossy(&cmd.output()?.stdout).trim().to_owned();
    if !signed_by_spotify(&out) {
        bail!("La descarga no lleva la firma de Spotify; no se ha instalado");
    }
    Ok(())
}

fn signed_by_spotify(out: &str) -> bool {
    out.split_once('|')
        .is_some_and(|(status, subject)| status == "Valid" && subject.split(", ").any(|p| p == "O=Spotify AB"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accepts_valid_spotify_signature() {
        assert!(signed_by_spotify("Valid|CN=Spotify AB, O=Spotify AB, L=Stockholm, C=SE"));
        assert!(!signed_by_spotify("NotSigned|"));
        assert!(!signed_by_spotify("HashMismatch|CN=Spotify AB, O=Spotify AB, C=SE"));
        assert!(!signed_by_spotify("Valid|CN=Otra, O=Not Spotify AB, C=SE"));
        assert!(!signed_by_spotify(""));
    }

    /// Recorre extracción y firma con archivos reales del sistema (un exe firmado por otro).
    #[cfg(windows)]
    #[test]
    fn extracts_and_rejects_foreign_exe() {
        let d = std::env::temp_dir().join(format!("mm-upd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("in/soloist")).unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();
        std::fs::copy(system32("where.exe"), d.join("in/soloist/soloist.exe")).unwrap();
        let ok = Command::new(system32("tar.exe"))
            .args(["-a", "-cf"])
            .arg(d.join("s.zip"))
            .arg("-C")
            .arg(d.join("in"))
            .arg("soloist")
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let exe = extract(&d.join("s.zip"), &d.join("out")).unwrap();
        assert!(exe.ends_with("soloist/soloist.exe"));
        assert!(verify_signature(&exe).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Con un Soloist real instalado, la firma debe aceptarse.
    #[cfg(windows)]
    #[test]
    fn accepts_installed_soloist() {
        let p = Path::new(r"C:\Program Files\soloist\soloist.exe");
        if p.exists() {
            verify_signature(p).unwrap();
        }
    }
}
