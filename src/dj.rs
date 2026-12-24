//! "Tu DJ": una mezcla por bloques cortos, cada uno con su tema y una frase que lo presenta.
//!
//! Alterna música conocida (lo que más escuchas, lo que oías antes, tus favoritas) con
//! música parecida. Spotify retiró sus recomendaciones para apps externas, así que los
//! artistas parecidos salen de ListenBrainz (datos abiertos). Allí solo se manda el
//! identificador público de un artista, nunca nada de tu cuenta. Las canciones se buscan
//! y suenan en Spotify. Si ListenBrainz no contesta, el DJ sigue con lo que hay en Spotify.

use crate::api::{Api, Artist, Track};
use crate::config::app_dir;
use anyhow::{bail, Context, Result};
use rand::seq::SliceRandom;
use rand::Rng;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Canciones por bloque: pocas, para que el ambiente cambie a menudo.
const BLOCK: usize = 5;
/// Artistas de los que se buscan parecidos en cada mezcla.
const SEEDS: usize = 3;

#[derive(Clone, Debug, Default)]
pub struct Block {
    pub title: String,
    pub intro: String,
    pub tracks: Vec<Track>,
}

/// Prepara una mezcla nueva. `used` son las canciones que no deben repetirse.
pub fn mix(api: &Api, similar: bool, mut used: HashSet<String>) -> Result<Vec<Block>> {
    // Lo que se sabe del usuario, todo a la vez. Si falta algo, se mezcla con el resto.
    let (now, before, artists, older_artists, recent, liked) = std::thread::scope(|s| {
        let now = s.spawn(|| api.top_tracks("short_term"));
        let before = s.spawn(|| api.top_tracks("long_term").unwrap_or_default());
        let artists = s.spawn(|| api.top_artists("short_term").unwrap_or_default());
        let older = s.spawn(|| api.top_artists("medium_term").unwrap_or_default());
        let recent = s.spawn(|| api.recently_played().unwrap_or_default());
        let liked = api.liked_sample().unwrap_or_default();
        (
            now.join(),
            before.join().unwrap_or_default(),
            artists.join().unwrap_or_default(),
            older.join().unwrap_or_default(),
            recent.join().unwrap_or_default(),
            liked,
        )
    });
    let now = match now {
        Ok(Ok(t)) => t,
        // Sin nada más con lo que mezclar, el error importa.
        Ok(Err(e)) if before.is_empty() && recent.is_empty() && liked.is_empty() => return Err(e),
        _ => Vec::new(),
    };
    let rng = &mut rand::thread_rng();

    // Lo que ha sonado hace un momento no se repite.
    used.extend(recent.iter().take(15).map(|t| t.uri.clone()));
    let now_uris: HashSet<&str> = now.iter().map(|t| t.uri.as_str()).collect();
    let forgotten: Vec<Track> = before.iter().filter(|t| !now_uris.contains(t.uri.as_str())).cloned().collect();
    let familiar = [
        Block { title: "Lo que no paras de poner".into(), intro: "Empezamos con tus canciones del último mes.".into(), tracks: pick(rng, &now, &mut used) },
        Block { title: "Hace tiempo que no suena".into(), intro: "Las escuchabas mucho y las tienes algo olvidadas.".into(), tracks: pick(rng, &forgotten, &mut used) },
        Block { title: "De tus favoritas".into(), intro: "Sacadas al azar de las canciones que te gustan.".into(), tracks: pick(rng, &liked, &mut used) },
    ];

    let mut seen = HashSet::new();
    let known: Vec<Artist> = artists.into_iter().chain(older_artists).filter(|a| seen.insert(a.uri.clone())).collect();
    let seeds = choose_seeds(rng, &known, &recent, &liked);
    let mut fresh = Vec::new();
    let mut cache = if similar { Similar::load() } else { Similar::default() };
    for seed in &seeds {
        let names = if similar { cache.to(&seed.name).unwrap_or_default() } else { Vec::new() };
        fresh.push(fresh_block(api, rng, seed, names, &mut used));
    }
    let blocks = interleave(familiar.into(), fresh);
    if blocks.is_empty() {
        bail!("Aún no hay suficiente música en tu cuenta para mezclar. Escucha algo y vuelve a probar.");
    }
    Ok(blocks)
}

/// Hasta `BLOCK` canciones al azar, sin repetir canción ni más de dos por artista.
fn pick(rng: &mut impl Rng, from: &[Track], used: &mut HashSet<String>) -> Vec<Track> {
    let mut order: Vec<&Track> = from.iter().filter(|t| !t.is_local && t.uri.starts_with("spotify:track:")).collect();
    order.shuffle(rng);
    let mut per_artist: HashMap<&str, u8> = HashMap::new();
    let mut out = Vec::new();
    for t in order {
        let n = per_artist.entry(t.artists.first().map_or("", |a| a.name.as_str())).or_default();
        if out.len() < BLOCK && *n < 2 && used.insert(t.uri.clone()) {
            *n += 1;
            out.push(t.clone());
        }
    }
    out
}

/// Artistas de partida: casi siempre de los más escuchados, distintos en cada mezcla.
fn choose_seeds(rng: &mut impl Rng, top: &[Artist], recent: &[Track], liked: &[Track]) -> Vec<Artist> {
    let mut pool: Vec<Artist> = top.iter().take(20).cloned().collect();
    if pool.len() < SEEDS {
        let mut seen: HashSet<String> = pool.iter().map(|a| a.uri.clone()).collect();
        for a in recent.iter().chain(liked).filter_map(|t| t.artists.first()) {
            if !a.name.is_empty() && seen.insert(a.uri.clone()) {
                pool.push(Artist { name: a.name.clone(), uri: a.uri.clone(), ..Default::default() });
            }
        }
        pool.truncate(20);
    }
    // Más probabilidad cuanto más arriba en la lista.
    let mut weighted: Vec<(f32, Artist)> = pool.into_iter().enumerate().map(|(i, a)| (rng.gen::<f32>() * (1.0 + i as f32 * 0.15), a)).collect();
    weighted.sort_by(|a, b| a.0.total_cmp(&b.0));
    weighted.into_iter().take(SEEDS).map(|(_, a)| a).collect()
}

/// Bloque de artistas del mismo estilo que `seed`; si no se conocen, más canciones suyas.
fn fresh_block(api: &Api, rng: &mut impl Rng, seed: &Artist, mut names: Vec<String>, used: &mut HashSet<String>) -> Block {
    names.shuffle(rng);
    names.truncate(BLOCK + 3);
    let mut tracks: Vec<Track> = Vec::new();
    // De tres en tres, para no saturar a Spotify.
    for group in names.chunks(3) {
        if tracks.len() >= BLOCK {
            break;
        }
        let found: Vec<Vec<Track>> = std::thread::scope(|s| {
            let jobs: Vec<_> = group.iter().map(|n| s.spawn(move || api.tracks_by(n).unwrap_or_default())).collect();
            jobs.into_iter().map(|j| j.join().unwrap_or_default()).collect()
        });
        for mut list in found {
            // Una por artista, entre las más conocidas.
            list.truncate(5);
            list.shuffle(rng);
            if let Some(t) = list.into_iter().find(|t| !used.contains(&t.uri)) {
                if tracks.len() < BLOCK {
                    used.insert(t.uri.clone());
                    tracks.push(t);
                }
            }
        }
    }
    if tracks.len() >= 3 {
        return Block {
            title: format!("Del estilo de {}", seed.name),
            intro: format!("Si te gusta {}, puede que esto también.", seed.name),
            tracks,
        };
    }
    let own: Vec<Track> = api.tracks_by(&seed.name).unwrap_or_default().into_iter().filter(|t| used.insert(t.uri.clone())).take(BLOCK - tracks.len()).collect();
    tracks.extend(own);
    Block { title: format!("Alrededor de {}", seed.name), intro: format!("Un rato con {}, de lo que más escuchas.", seed.name), tracks }
}

/// Conocido, parecido, conocido, parecido…
fn interleave(a: Vec<Block>, b: Vec<Block>) -> Vec<Block> {
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    let mut out = Vec::new();
    loop {
        let (x, y) = (a.next(), b.next());
        if x.is_none() && y.is_none() {
            return out;
        }
        out.extend(x.into_iter().chain(y).filter(|b| !b.tracks.is_empty()));
    }
}

// ───────────────────────────── Artistas parecidos ─────────────────────────────

/// Recuerda en disco lo ya preguntado: son servicios gratuitos y no conviene abusar.
#[derive(Default)]
struct Similar {
    known: HashMap<String, Vec<String>>,
}

const FILE: &str = "parecidos.json";
const MAX_CACHED: usize = 300;

impl Similar {
    fn load() -> Self {
        let text = std::fs::read_to_string(app_dir().join(FILE)).unwrap_or_default();
        Self { known: serde_json::from_str(&text).unwrap_or_default() }
    }

    fn to(&mut self, artist: &str) -> Result<Vec<String>> {
        let key = artist.to_lowercase();
        if let Some(v) = self.known.get(&key) {
            return Ok(v.clone());
        }
        let names = ask(artist)?;
        if self.known.len() >= MAX_CACHED {
            self.known.clear();
        }
        self.known.insert(key, names.clone());
        if let Ok(s) = serde_json::to_string(&self.known) {
            let _ = std::fs::write(app_dir().join(FILE), s);
        }
        Ok(names)
    }
}

/// (MusicBrainz, ListenBrainz)
fn services() -> (String, String) {
    #[cfg(feature = "pruebas")]
    if let Ok(b) = std::env::var("MICROMUSIC_PARECIDOS") {
        return (b.clone(), b);
    }
    ("https://musicbrainz.org/ws/2".into(), "https://api.listenbrainz.org/1".into())
}

fn ask(artist: &str) -> Result<Vec<String>> {
    let (mb, lb) = services();
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(12))
        .user_agent(concat!("MicroMusic/", env!("CARGO_PKG_VERSION")))
        .build();
    let query = format!("artist:\"{}\"", artist.replace(['"', '\\'], " "));
    let found = fetch(|| agent.get(&format!("{mb}/artist/")).query("query", &query).query("fmt", "json").query("limit", "5"))?;
    let id = artist_id(&found, artist)?.context("Artista desconocido")?;
    let radio = fetch(|| {
        agent
            .get(&format!("{lb}/lb-radio/artist/{id}"))
            .query("mode", "easy")
            .query("max_similar_artists", "25")
            .query("max_recordings_per_artist", "1")
            .query("pop_begin", "0")
            .query("pop_end", "100")
    })?;
    similar_names(&radio, artist)
}

/// MusicBrainz admite una petición por segundo y a veces pide volver a probar.
fn fetch(req: impl Fn() -> ureq::Request) -> Result<String> {
    let mut last = None;
    for wait in [0, 1500, 3000] {
        std::thread::sleep(Duration::from_millis(wait));
        match req().call() {
            Ok(r) => return Ok(r.into_string()?),
            Err(ureq::Error::Status(code, _)) if code < 500 && code != 429 => bail!("HTTP {code}"),
            Err(e) => last = Some(e),
        }
    }
    Err(last.map_or_else(|| anyhow::anyhow!("Sin respuesta"), Into::into))
}

/// Solo vale un artista que se llame igual: mejor ninguno que el equivocado.
fn artist_id(json: &str, name: &str) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Found {
        #[serde(default)]
        artists: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        name: String,
    }
    let f: Found = serde_json::from_str(json)?;
    let id = f.artists.into_iter().find(|a| a.name.to_lowercase() == name.to_lowercase()).map(|a| a.id);
    Ok(id.filter(|i| i.chars().all(|c| c.is_ascii_hexdigit() || c == '-')))
}

fn similar_names(json: &str, seed: &str) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Rec {
        similar_artist_name: Option<String>,
    }
    let by_artist: HashMap<String, Vec<Rec>> = serde_json::from_str(json)?;
    let mut names: Vec<String> = by_artist
        .into_values()
        .filter_map(|r| r.into_iter().next()?.similar_artist_name)
        .filter(|n| !n.is_empty() && n.to_lowercase() != seed.to_lowercase())
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ArtistRef;

    fn t(n: usize, artist: &str) -> Track {
        Track {
            uri: format!("spotify:track:{n}"),
            artists: vec![ArtistRef { name: artist.into(), uri: String::new() }],
            ..Default::default()
        }
    }

    #[test]
    fn blocks_do_not_repeat() {
        let rng = &mut rand::thread_rng();
        let all: Vec<Track> = (0..12).map(|n| t(n, &format!("a{}", n % 4))).collect();
        let mut used = HashSet::from(["spotify:track:0".to_owned()]);
        let (a, b) = (pick(rng, &all, &mut used), pick(rng, &all, &mut used));
        assert_eq!((a.len(), b.len()), (5, 5));
        let uris: HashSet<&String> = a.iter().chain(&b).map(|t| &t.uri).collect();
        assert_eq!(uris.len(), 10);
        assert!(!uris.contains(&"spotify:track:0".to_owned()));
        // Con un solo artista, dos canciones como mucho.
        let same: Vec<Track> = (20..30).map(|n| t(n, "uno")).collect();
        assert_eq!(pick(rng, &same, &mut used).len(), 2);
    }

    #[test]
    fn alternates_and_drops_empty_blocks() {
        let b = |title: &str, n: usize| Block { title: title.into(), tracks: vec![t(0, "x"); n], ..Default::default() };
        let r = interleave(vec![b("a", 1), b("b", 0), b("c", 1)], vec![b("1", 1), b("2", 1)]);
        assert_eq!(r.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), ["a", "1", "2", "c"]);
    }

    #[test]
    fn seeds_work_without_top_artists() {
        let rng = &mut rand::thread_rng();
        let recent: Vec<Track> = (0..5).map(|n| Track { artists: vec![ArtistRef { name: format!("a{n}"), uri: format!("u{n}") }], ..Default::default() }).collect();
        assert_eq!(choose_seeds(rng, &[], &recent, &[]).len(), SEEDS);
        assert!(choose_seeds(rng, &[], &[], &[]).is_empty());
    }

    #[test]
    fn reads_similar_artists() {
        let found = r#"{"artists":[{"id":"aa-1","name":"Otra Banda"},{"id":"bb-2","name":"La Banda"}]}"#;
        assert_eq!(artist_id(found, "la banda").unwrap().as_deref(), Some("bb-2"));
        assert_eq!(artist_id(found, "Nadie").unwrap(), None);
        assert_eq!(artist_id(r#"{"artists":[{"id":"../x","name":"A"}]}"#, "A").unwrap(), None);
        let radio = r#"{"1":[{"similar_artist_name":"B"}],"2":[{"similar_artist_name":"La Banda"}],"3":[],"4":[{"similar_artist_name":"A"}]}"#;
        assert_eq!(similar_names(radio, "La Banda").unwrap(), ["A", "B"]);
        assert!(similar_names(r#"{"code":401,"error":"x"}"#, "A").is_err());
    }
}
