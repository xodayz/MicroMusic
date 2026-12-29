//! Configuración persistente (en `%APPDATA%\MicroMusic` en Windows).

use crate::audio::Gains;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Ajustes que el usuario rellena en la pantalla "Ajustes".
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    /// Client ID de tu app en developer.spotify.com/dashboard.
    pub client_id: String,
    /// Ruta a soloist.exe (vacío = no usar Soloist, solo modo mando a distancia).
    pub soloist_path: String,
    /// API key de Spotify Soloist (se guarda en texto plano en tu carpeta de usuario).
    pub soloist_api_key: String,
    /// Nombre con el que aparece el dispositivo en Spotify Connect.
    pub device_name: String,
    /// Arrancar Soloist automáticamente al abrir la app.
    pub autostart_soloist: bool,
    /// Descargar la versión nueva de Soloist cuando la actual está a punto de caducar.
    pub auto_update_soloist: bool,
    /// Avisar cuando haya una versión nueva de MicroMusic.
    pub check_updates: bool,
    /// El DJ pregunta a ListenBrainz por artistas parecidos.
    pub similar_artists: bool,
    /// Normalización de volumen: "auto" | "off" | "quiet" | "normal" | "loud" (Soloist ≥ 2.1).
    pub normalization: String,
    /// La guía de la primera vez ya se terminó (o se saltó).
    pub setup_done: bool,
    /// Paso por el que iba, por si se cierra la app a medias.
    pub setup_step: usize,
    /// Id de la paleta de colores (ver `themes.rs`).
    pub palette: String,
    pub recent_searches: Vec<String>,
    /// Última versión cuyas novedades ya se enseñaron (ver `news.rs`).
    pub seen_version: String,
    /// Barra lateral encogida, solo con iconos.
    pub nav_small: bool,
    pub eq_on: bool,
    /// Lo que sube o baja cada banda, en dB.
    pub eq: Gains,
    pub eq_presets: Vec<EqPreset>,
    /// Soloist se queda con la salida de audio para él solo (Soloist ≥ 2.1).
    pub exclusive: bool,
    /// Apuntar cuánto se escucha (ver `stats.rs`).
    pub stats: bool,
    /// Carpetas de playlists. Spotify no comparte las suyas: estas solo existen aquí.
    pub folders: Vec<Folder>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Folder {
    pub name: String,
    /// URI de cada playlist. Cada una está como mucho en una carpeta.
    pub items: Vec<String>,
    pub open: bool,
}

/// Mete `uri` en la carpeta `to`, o la saca de la que esté si es `None`.
pub fn move_to_folder(folders: &mut [Folder], uri: &str, to: Option<usize>) {
    folders.iter_mut().for_each(|f| f.items.retain(|u| u != uri));
    if let Some(f) = to.and_then(|i| folders.get_mut(i)) {
        f.items.push(uri.to_owned());
    }
}

/// Ajuste del ecualizador guardado por el usuario.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EqPreset {
    pub name: String,
    pub gains: Gains,
}

pub const MAX_PRESETS: usize = 5;

impl Default for Config {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            soloist_path: String::new(),
            soloist_api_key: String::new(),
            device_name: "MicroMusic".to_owned(),
            autostart_soloist: true,
            auto_update_soloist: true,
            check_updates: true,
            similar_artists: true,
            normalization: "auto".to_owned(),
            setup_done: false,
            setup_step: 0,
            palette: "micromusic".to_owned(),
            recent_searches: Vec::new(),
            seen_version: String::new(),
            nav_small: false,
            eq_on: false,
            eq: [0.0; 10],
            eq_presets: Vec::new(),
            exclusive: false,
            stats: false,
            folders: Vec::new(),
        }
    }
}

/// Tokens OAuth guardados entre sesiones.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Segundos desde UNIX epoch en los que caduca `access_token`.
    pub expires_at: u64,
    /// Cuándo aceptó el usuario el permiso. El refresh token dura 6 meses desde entonces.
    #[serde(default)]
    pub authorized_at: u64,
    /// Permisos concedidos (separados por espacios).
    #[serde(default)]
    pub scope: String,
}

/// Carpeta de datos alternativa (variable `MICROMUSIC_DIR`), para probar sin tocar la normal.
pub fn custom_dir() -> Option<PathBuf> {
    std::env::var_os("MICROMUSIC_DIR").filter(|d| !d.is_empty()).map(PathBuf::from)
}

pub fn app_dir() -> PathBuf {
    let dir = custom_dir().unwrap_or_else(|| dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("MicroMusic"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub(crate) fn load_json<T: for<'de> Deserialize<'de> + Default>(name: &str) -> T {
    std::fs::read_to_string(app_dir().join(name))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_json<T: Serialize>(name: &str, value: &T) {
    if let Ok(s) = serde_json::to_string_pretty(value) {
        let _ = std::fs::write(app_dir().join(name), s);
    }
}

/// Sin sangrado ni saltos de línea, para lo que crece.
pub(crate) fn save_compact<T: Serialize>(name: &str, value: &T) {
    if let Ok(s) = serde_json::to_string(value) {
        let _ = std::fs::write(app_dir().join(name), s);
    }
}

pub(crate) fn remove_data(name: &str) {
    let _ = std::fs::remove_file(app_dir().join(name));
}

impl Config {
    pub fn load() -> Self {
        load_json("config.json")
    }
    pub fn save(&self) {
        save_json("config.json", self);
    }
}

impl Tokens {
    pub fn load() -> Option<Self> {
        let t: Tokens = load_json("tokens.json");
        (!t.refresh_token.is_empty()).then_some(t)
    }
    pub fn save(&self) {
        save_json("tokens.json", self);
    }
    pub fn delete() {
        remove_data("tokens.json");
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_playlist_is_in_one_folder() {
        let mut f = vec![Folder { name: "a".into(), ..Default::default() }, Folder { name: "b".into(), ..Default::default() }];
        move_to_folder(&mut f, "x", Some(0));
        move_to_folder(&mut f, "x", Some(1));
        assert_eq!((f[0].items.len(), f[1].items.as_slice()), (0, ["x".to_owned()].as_slice()));
        move_to_folder(&mut f, "x", None);
        assert!(f.iter().all(|f| f.items.is_empty()));
    }

    /// Un archivo de una versión anterior no trae lo nuevo, pero conserva lo suyo.
    #[test]
    fn reads_older_settings() {
        let c: Config = serde_json::from_str(r#"{"device_name":"Salón","eq_on":true}"#).unwrap();
        assert_eq!((c.device_name.as_str(), c.eq_on, c.exclusive, c.stats, c.folders.len()), ("Salón", true, false, false, 0));
    }
}
