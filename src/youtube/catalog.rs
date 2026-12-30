//! Lo que las pantallas necesitan de YouTube Music, con las mismas preguntas que `Api` le hace
//! a Spotify. Se conecta al hacer la primera.

use super::parse::{self, all, first, text};
use super::player::{Player, Stream};
use super::session::{Client, Offline, Session};
use crate::api::{AlbumRef, Artist, Image, Paging, Playlist, SearchResults, Track, User};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Pasado este tiempo se vuelve a leer la web: cambia de reproductor varias veces por semana.
const RECONNECT: Duration = Duration::from_secs(4 * 3600);
/// Playlist donde YouTube Music guarda los «me gusta».
pub const LIKED: &str = "youtube:playlist:LM";

type Songs<'a> = &'a mut dyn FnMut(Vec<Track>, Option<u32>) -> bool;

/// Los filtros de la búsqueda, tal como los manda la web.
const TRACKS: &str = "EgWKAQIIAWoMEA4QChADEAQQCRAF";
const ALBUMS: &str = "EgWKAQIYAWoMEA4QChADEAQQCRAF";
const ARTISTS: &str = "EgWKAQIgAWoMEA4QChADEAQQCRAF";
const PLAYLISTS: &str = "EgeKAQQoAEABagwQDhAKEAMQBBAJEAU%3D";

/// Lo que se va sabiendo y ahorra preguntas.
#[derive(Default)]
struct Memo {
    me: String,
    songs: HashMap<String, Track>,
    liked: HashMap<String, bool>,
    /// Canción y sitio de cada fila de la última playlist propia abierta.
    places: (String, Vec<(String, String)>),
    /// Por dónde sigue cada búsqueda.
    more: HashMap<(String, String), String>,
    faces: HashMap<String, Vec<Image>>,
    /// La última página, que se suele pedir dos veces seguidas.
    page: Option<(String, Arc<Value>)>,
}

pub struct Catalog {
    session: Mutex<Session>,
    client: Mutex<Option<(Client, Instant)>>,
    player: Player,
    memo: Mutex<Memo>,
    /// Varias partes de la portada lo quieren a la vez.
    history: Mutex<Option<(Instant, Vec<Track>)>>,
}

fn id_of(uri: &str) -> &str {
    uri.rsplit(':').next().unwrap_or("")
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Catalog {
    pub fn new(session: Session) -> Self {
        Self { session: Mutex::new(session), client: Mutex::default(), player: Player::default(), memo: Mutex::default(), history: Mutex::default() }
    }

    pub fn client(&self) -> Result<Client> {
        let mut slot = lock(&self.client);
        if let Some((c, at)) = slot.as_ref() {
            if at.elapsed() < RECONNECT {
                return Ok(c.clone());
            }
            *lock(&self.session) = c.session();
        }
        let session = lock(&self.session).clone();
        let c = retry(|| Client::connect(session.clone()))?;
        // Google renueva las cookies: se guardan, salvo que ya se haya cerrado la sesión.
        if Session::load().is_some() {
            let _ = c.session().save();
        }
        *slot = Some((c.clone(), Instant::now()));
        Ok(c)
    }

    /// Obliga a leer la web otra vez, por si cambió de reproductor.
    pub fn reconnect(&self) {
        if let Some((c, _)) = lock(&self.client).take() {
            *lock(&self.session) = c.session();
        }
    }

    pub fn warm_up(&self) -> Result<()> {
        self.player.warm_up(&self.client()?)
    }

    pub fn stream(&self, id: &str) -> Result<Stream> {
        self.player.resolve(&self.client()?, id)
    }

    /// Leer se repite ante un corte de red; escribir no, para no hacerlo dos veces.
    fn read(&self, endpoint: &str, body: Value) -> Result<Value> {
        let c = self.client()?;
        retry(|| c.post(endpoint, body.clone()))
    }

    fn write(&self, endpoint: &str, body: Value) -> Result<Value> {
        self.client()?.post(endpoint, body)
    }

    fn browse(&self, id: &str) -> Result<Value> {
        self.read("browse", json!({ "browseId": id }))
    }

    fn page(&self, id: &str) -> Result<Arc<Value>> {
        if let Some((_, v)) = lock(&self.memo).page.take_if(|p| p.0 == id) {
            return Ok(v);
        }
        let v = Arc::new(self.browse(id)?);
        lock(&self.memo).page = Some((id.to_owned(), v.clone()));
        Ok(v)
    }

    /// Apunta lo que se sabe de cada canción y se queda con ella.
    fn note(&self, songs: Vec<parse::Song>) -> Vec<Track> {
        let mut memo = lock(&self.memo);
        songs
            .into_iter()
            .map(|s| {
                let id = s.track.id.clone().unwrap_or_default();
                if let Some(l) = s.liked {
                    memo.liked.insert(id.clone(), l);
                }
                memo.songs.insert(id, s.track.clone());
                s.track
            })
            .collect()
    }

    /// Una lista entera, página a página. `f` recibe cada respuesta y dice si se sigue.
    fn follow(&self, endpoint: &str, start: &Value, f: &mut dyn FnMut(&Value) -> Result<bool>) -> Result<()> {
        let mut seen = HashSet::new();
        let mut next = parse::more(start);
        if !f(start)? {
            return Ok(());
        }
        while let Some(token) = next.filter(|t| seen.insert(t.clone())) {
            let v = self.read(endpoint, json!({ "continuation": token }))?;
            next = parse::more(&v);
            if !f(&v)? {
                break;
            }
        }
        Ok(())
    }

    // ── Usuario y biblioteca ──

    pub fn me(&self) -> Result<User> {
        let v = self.read("account/account_menu", json!({}))?;
        let a = first(&v, "activeAccountHeaderRenderer");
        let name = text(&a["accountName"]);
        if name.is_empty() {
            bail!("YouTube Music no dijo de quién es la cuenta");
        }
        let handle = text(&a["channelHandle"]);
        let id = if handle.is_empty() { name.clone() } else { handle };
        lock(&self.memo).me = id.clone();
        Ok(User { id, display_name: Some(name), images: Some(parse::images(&a["accountPhoto"])) })
    }

    fn collection<T>(&self, id: &str, pick: impl Fn(parse::Page) -> Option<T>) -> Result<Vec<T>> {
        let v = self.browse(id)?;
        // La pantalla trae otras pestañas detrás: solo cuenta la abierta.
        let grid = [first(&v, "gridRenderer"), first(&v, "musicShelfRenderer")].into_iter().find(|g| !g.is_null()).unwrap_or(&Value::Null);
        let mut out = Vec::new();
        self.follow("browse", grid, &mut |v| {
            out.extend(parse::pages(v).into_iter().filter_map(&pick));
            Ok(out.len() < 1000)
        })?;
        Ok(out)
    }

    pub fn my_playlists(&self) -> Result<Vec<Playlist>> {
        let me = lock(&self.memo).me.clone();
        // «Me gusta» y los episodios guardados ya tienen su sitio, o no se usan.
        self.collection("FEmusic_liked_playlists", |p| p.playlist(&me).filter(|p| p.id != "LM" && p.id != "SE"))
    }

    pub fn saved_albums(&self) -> Result<Vec<AlbumRef>> {
        self.collection("FEmusic_liked_albums", parse::Page::album)
    }

    pub fn followed_artists(&self) -> Result<Vec<Artist>> {
        let list = self.collection("FEmusic_library_corpus_artists", parse::Page::artist)?;
        let mut memo = lock(&self.memo);
        for a in &list {
            memo.faces.insert(a.uri.clone(), a.images.clone().unwrap_or_default());
        }
        Ok(list)
    }

    /// Lo escuchado, de lo último a lo más antiguo.
    pub fn history(&self) -> Result<Vec<Track>> {
        let mut kept = lock(&self.history);
        if let Some((_, t)) = kept.as_ref().filter(|k| k.0.elapsed() < Duration::from_secs(60)) {
            return Ok(t.clone());
        }
        let v = self.browse("FEmusic_history")?;
        let mut seen = HashSet::new();
        let list: Vec<Track> = self.note(parse::songs(&v)).into_iter().filter(|t| seen.insert(t.uri.clone())).collect();
        *kept = Some((Instant::now(), list.clone()));
        Ok(list)
    }

    /// Los artistas que más salen en el historial.
    pub fn top_artists(&self) -> Result<Vec<Artist>> {
        let mut out = most_heard(&self.history()?);
        out.truncate(12);
        let missing: Vec<Artist> = {
            let memo = lock(&self.memo);
            out.iter().filter(|a| !memo.faces.contains_key(&a.uri)).cloned().collect()
        };
        // Sus fotos, de cuatro en cuatro.
        for group in missing.chunks(4) {
            std::thread::scope(|s| {
                for a in group {
                    s.spawn(|| {
                        let found = self.find(ARTISTS, &a.name).unwrap_or_default();
                        let face = parse::pages(&found).into_iter().find(|p| p.uri == a.uri).map(|p| p.images);
                        lock(&self.memo).faces.insert(a.uri.clone(), face.unwrap_or_default());
                    });
                }
            });
        }
        let memo = lock(&self.memo);
        for a in &mut out {
            a.images = memo.faces.get(&a.uri).filter(|i| !i.is_empty()).cloned();
        }
        Ok(out)
    }

    /// Las playlists que YouTube Music propone en su portada.
    pub fn suggestions(&self) -> Result<Vec<Playlist>> {
        let v = self.browse("FEmusic_home")?;
        let mut out: Vec<Playlist> = Vec::new();
        self.follow("browse", &v, &mut |v| {
            out.extend(parse::pages(v).into_iter().filter_map(|p| p.playlist("")).filter(|p| p.id != "LM" && p.id != "SE"));
            Ok(out.len() < 12)
        })?;
        let mut seen = HashSet::new();
        out.retain(|p| seen.insert(p.id.clone()));
        Ok(out)
    }

    pub fn are_saved(&self, uris: &[String]) -> Result<Vec<bool>> {
        let ids: Vec<&str> = uris.iter().filter(|u| crate::api::is_song(u)).map(|u| id_of(u)).collect();
        let unknown: Vec<&str> = ids.into_iter().filter(|i| !lock(&self.memo).liked.contains_key(*i)).collect();
        if !unknown.is_empty() {
            self.fetch(&unknown)?;
        }
        // De lo demás ya informa la biblioteca, que se carga entera.
        let memo = lock(&self.memo);
        Ok(uris.iter().map(|u| memo.liked.get(id_of(u)).copied().unwrap_or(false)).collect())
    }

    pub fn set_saved(&self, uri: &str, saved: bool) -> Result<()> {
        let id = id_of(uri);
        let like = |target: Value| self.write(if saved { "like/like" } else { "like/removelike" }, json!({ "target": target }));
        match uri.split(':').nth(1) {
            Some("track") => {
                like(json!({ "videoId": id }))?;
                lock(&self.memo).liked.insert(id.to_owned(), saved);
            }
            Some("playlist") => drop(like(json!({ "playlistId": id }))?),
            Some("album") => {
                // Se guarda la playlist que lleva dentro.
                let page = self.page(id)?;
                let list = all(&page, "playlistId").into_iter().filter_map(Value::as_str).find(|p| p.starts_with("OLAK"));
                like(json!({ "playlistId": list.ok_or_else(|| anyhow!("Este álbum no se puede guardar"))? }))?;
            }
            Some("artist") => {
                let page = self.page(id)?;
                let channel = first(&page, "subscribeButtonRenderer")["channelId"].as_str().ok_or_else(|| anyhow!("A este artista no se le puede seguir"))?;
                self.write(if saved { "subscription/subscribe" } else { "subscription/unsubscribe" }, json!({ "channelIds": [channel] }))?;
            }
            _ => bail!("Esto no se puede guardar en YouTube Music"),
        }
        Ok(())
    }

    // ── Playlists ──

    pub fn playlist(&self, id: &str) -> Result<Playlist> {
        let page = self.page(&format!("VL{id}"))?;
        let h = first(&page, "musicResponsiveHeaderRenderer");
        let title = text(&h["title"]);
        if title.is_empty() {
            bail!("Esta playlist ya no está disponible en YouTube Music.");
        }
        let edit = first(&page, "musicPlaylistEditHeaderRenderer");
        let who = [first(&h["facepile"], "content").as_str().map(str::to_owned), Some(text(&h["straplineTextOne"]))].into_iter().flatten().find(|s| !s.is_empty());
        let mut p = Playlist {
            id: id.to_owned(),
            name: title,
            uri: format!("youtube:playlist:{id}"),
            description: Some(text(&first(&h["description"], "musicDescriptionShelfRenderer")["description"])),
            images: Some(parse::images(&h["thumbnail"])),
            public: Some(edit["privacy"] == "PUBLIC"),
            ..Default::default()
        };
        p.owner.id = if edit.is_null() { String::new() } else { lock(&self.memo).me.clone() };
        p.owner.display_name = Some(who.unwrap_or_else(|| "YouTube Music".into()));
        let count = text(&h["secondSubtitle"]).split(" • ").find(|s| s.contains("canci") || s.contains("pista")).and_then(parse::number);
        p.items = Some(crate::api::CountRef { total: count });
        Ok(p)
    }

    pub fn playlist_tracks(&self, id: &str, f: Songs) -> Result<()> {
        let page = self.page(&format!("VL{id}"))?;
        let mut places = Vec::new();
        let list = first(&page, "musicPlaylistShelfRenderer");
        self.follow("browse", list, &mut |v| {
            let songs = parse::songs(v);
            places.extend(songs.iter().filter_map(|s| Some((s.track.id.clone()?, s.place.clone()?))));
            Ok(f(self.note(songs), None))
        })?;
        lock(&self.memo).places = (id.to_owned(), places);
        Ok(())
    }

    pub fn liked_tracks(&self, f: Songs) -> Result<()> {
        self.playlist_tracks("LM", f)
    }

    pub fn liked_sample(&self) -> Result<Vec<Track>> {
        let v = self.browse("VLLM")?;
        Ok(self.note(parse::songs(first(&v, "musicPlaylistShelfRenderer"))))
    }

    pub fn create_playlist(&self, name: &str, description: &str, public: bool) -> Result<Playlist> {
        let v = self.write("playlist/create", json!({ "title": name, "description": description, "privacyStatus": privacy(public) }))?;
        let id = v["playlistId"].as_str().ok_or_else(|| anyhow!("YouTube Music no creó la playlist"))?.to_owned();
        Ok(Playlist { uri: format!("youtube:playlist:{id}"), id, name: name.to_owned(), ..Default::default() })
    }

    fn edit(&self, id: &str, actions: Vec<Value>) -> Result<()> {
        lock(&self.memo).page = None;
        let v = self.write("browse/edit_playlist", json!({ "playlistId": id, "actions": actions }))?;
        match v["status"].as_str() {
            Some("STATUS_SUCCEEDED") => Ok(()),
            _ => bail!("Error: YouTube Music no guardó el cambio en la playlist"),
        }
    }

    pub fn edit_playlist(&self, id: &str, name: &str, description: &str, public: bool) -> Result<()> {
        self.edit(id, vec![
            json!({ "action": "ACTION_SET_PLAYLIST_NAME", "playlistName": name }),
            json!({ "action": "ACTION_SET_PLAYLIST_DESCRIPTION", "playlistDescription": description }),
            json!({ "action": "ACTION_SET_PLAYLIST_PRIVACY", "playlistPrivacy": privacy(public) }),
        ])
    }

    pub fn set_playlist_image(&self, id: &str, jpeg: &[u8]) -> Result<()> {
        let blob = self.client()?.upload_cover(id, jpeg)?;
        self.edit(id, vec![json!({
            "action": "ACTION_SET_CUSTOM_THUMBNAIL",
            "addedCustomThumbnail": {
                "imageKey": { "type": "PLAYLIST_IMAGE_TYPE_CUSTOM_THUMBNAIL", "name": "studio_square_thumbnail" },
                "playlistScottyEncryptedBlobId": blob,
            },
        })])
    }

    pub fn delete_playlist(&self, id: &str) -> Result<()> {
        self.write("playlist/delete", json!({ "playlistId": id })).map(drop)
    }

    pub fn add_to_playlist(&self, id: &str, uris: &[String]) -> Result<()> {
        self.edit(id, uris.iter().map(|u| json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": id_of(u) })).collect())
    }

    /// Las filas de la playlist, si es la que está abierta.
    fn places(&self, id: &str) -> Result<Vec<(String, String)>> {
        let memo = lock(&self.memo);
        (memo.places.0 == id).then(|| memo.places.1.clone()).ok_or_else(|| anyhow!("Error: la playlist cambió mientras tanto. Vuelve a intentarlo."))
    }

    pub fn remove_from_playlist(&self, id: &str, uri: &str) -> Result<()> {
        let mut rows = self.places(id)?;
        let song = id_of(uri);
        let actions: Vec<Value> = rows.iter().filter(|r| r.0 == song).map(|r| json!({ "action": "ACTION_REMOVE_VIDEO", "removedVideoId": song, "setVideoId": r.1 })).collect();
        if actions.is_empty() {
            bail!("Error: esa canción ya no está en la playlist");
        }
        self.edit(id, actions)?;
        rows.retain(|r| r.0 != song);
        lock(&self.memo).places = (id.to_owned(), rows);
        Ok(())
    }

    pub fn move_in_playlist(&self, id: &str, from: usize, before: usize) -> Result<()> {
        let mut rows = self.places(id)?;
        let action = move_action(&mut rows, from, before).ok_or_else(|| anyhow!("Error: esa canción ya no está en la playlist"))?;
        self.edit(id, vec![action])?;
        lock(&self.memo).places = (id.to_owned(), rows);
        Ok(())
    }

    // ── Álbumes, artistas y búsqueda ──

    pub fn album(&self, id: &str) -> Result<(AlbumRef, Vec<Track>)> {
        let page = self.page(id)?;
        let h = first(&page, "musicResponsiveHeaderRenderer");
        let name = text(&h["title"]);
        if name.is_empty() {
            bail!("Este álbum ya no está disponible en YouTube Music.");
        }
        let kind = text(&h["subtitle"]);
        let line = parse::Page { id: id.into(), uri: format!("youtube:album:{id}"), title: name, line: h["subtitle"].clone(), images: parse::images(&h["thumbnail"]), own: false };
        let mut album = line.album().ok_or_else(|| anyhow!("Álbum desconocido"))?;
        album.album_type = kind.starts_with("Single").then(|| "single".into());
        album.artists = all(&h["straplineTextOne"], "runs").first().into_iter().flat_map(|r| r.as_array().into_iter().flatten()).filter_map(|r| {
            let id = r["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str()?;
            Some(crate::api::ArtistRef { name: parse::artist_name(r["text"].as_str()?), uri: format!("youtube:artist:{id}") })
        }).collect();
        // Detrás van otros discos: solo cuenta la primera lista.
        let mut tracks = parse::songs(first(&page, "musicShelfRenderer"));
        for s in &mut tracks {
            s.track.album = Some(album.clone());
            // Las que son de un solo artista no lo repiten en cada fila.
            if s.track.artists.iter().all(|a| a.uri.is_empty()) {
                s.track.artists = album.artists.clone();
            }
        }
        Ok((album, self.note(tracks)))
    }

    pub fn artist(&self, id: &str) -> Result<Artist> {
        let page = self.page(id)?;
        let h = ["musicImmersiveHeaderRenderer", "musicVisualHeaderRenderer", "musicHeaderRenderer"].into_iter().map(|k| first(&page, k)).find(|h| !h.is_null()).unwrap_or(&Value::Null);
        let name = text(&h["title"]);
        if name.is_empty() {
            bail!("Este artista ya no está disponible en YouTube Music.");
        }
        let artist = Artist { id: id.to_owned(), name, uri: format!("youtube:artist:{id}"), images: Some(parse::images(&h["thumbnail"])) };
        // Se vuelve a usar para sus canciones y sus discos.
        lock(&self.memo).page = Some((id.to_owned(), page));
        Ok(artist)
    }

    pub fn artist_popular(&self, id: &str) -> Result<Vec<Track>> {
        let page = self.page(id)?;
        let mut tracks = self.note(parse::songs(first(&page, "musicShelfRenderer")));
        lock(&self.memo).page = Some((id.to_owned(), page));
        self.complete(&mut tracks);
        Ok(tracks)
    }

    pub fn artist_albums(&self, id: &str) -> Result<Vec<AlbumRef>> {
        let page = self.page(id)?;
        let mut out: Vec<AlbumRef> = Vec::new();
        for shelf in all(&page, "musicCarouselShelfRenderer") {
            // «Ver todos», si no caben en la página.
            let more = &first(shelf, "moreContentButton");
            let target = first(more, "browseEndpoint");
            let full = target["browseId"].as_str().filter(|b| b.starts_with("MPAD")).and_then(|b| self.read("browse", json!({ "browseId": b, "params": target["params"] })).ok());
            out.extend(parse::pages(full.as_ref().unwrap_or(shelf)).into_iter().filter_map(parse::Page::album));
        }
        let mut seen = HashSet::new();
        out.retain(|a| seen.insert(a.uri.clone()));
        Ok(out)
    }

    fn find(&self, filter: &str, q: &str) -> Result<Value> {
        self.read("search", json!({ "query": q, "params": filter }))
    }

    pub fn tracks_by(&self, name: &str) -> Result<Vec<Track>> {
        let mut t = self.note(parse::songs(&self.find(TRACKS, name)?));
        t.retain(|t| t.artists.iter().any(|a| a.name.to_lowercase() == name.to_lowercase()));
        Ok(t)
    }

    /// `kinds`, como en `Api::search`. `more` pide lo que sigue de la misma búsqueda.
    pub fn search(&self, q: &str, kinds: &str, more: bool) -> Result<SearchResults> {
        let wants = |k: &str| kinds.split(',').any(|t| t == k);
        let every = kinds.contains(',');
        let get = |kind: &str, filter: &str| -> Result<Option<(Value, Option<String>)>> {
            if !wants(kind) {
                return Ok(None);
            }
            let key = (q.to_owned(), kind.to_owned());
            let v = match lock(&self.memo).more.remove(&key).filter(|_| more) {
                Some(token) => self.read("search", json!({ "continuation": token }))?,
                None if more => return Ok(None),
                None => self.find(filter, q)?,
            };
            let next = parse::more(&v);
            if let Some(n) = &next {
                lock(&self.memo).more.insert(key, n.clone());
            }
            Ok(Some((v, next)))
        };
        let lost = |_| anyhow!("hilo interrumpido");
        // Todo a la vez: son búsquedas independientes.
        let (t, al, ar, pl, best) = std::thread::scope(|s| {
            let al = s.spawn(|| get("album", ALBUMS));
            let ar = s.spawn(|| get("artist", ARTISTS));
            let pl = s.spawn(|| get("playlist", PLAYLISTS));
            let best = every.then(|| s.spawn(|| self.read("search", json!({ "query": q }))));
            let t = get("track", TRACKS);
            anyhow::Ok((t?, al.join().map_err(lost)??, ar.join().map_err(lost)??, pl.join().map_err(lost)??, best.and_then(|b| b.join().ok()?.ok())))
        })?;
        let keep = if every { 10 } else { usize::MAX };
        fn list<T>(r: Option<(Value, Option<String>)>, keep: usize, pick: impl Fn(parse::Page) -> Option<T>) -> Option<Paging<Option<T>>> {
            r.map(|(v, next)| Paging { items: parse::pages(&v).into_iter().filter_map(pick).take(keep).map(Some).collect(), total: None, next })
        }
        Ok(SearchResults {
            tracks: t.map(|(v, next)| Paging { items: self.note(parse::songs(&v)).into_iter().take(keep).collect(), total: None, next }),
            albums: list(al, keep, parse::Page::album),
            artists: list(ar, keep, parse::Page::artist),
            playlists: list(pl, keep, |p| p.playlist("")),
            best: best.as_ref().and_then(parse::best),
            ..Default::default()
        })
    }

    // ── Para el reproductor ──

    /// Pregunta por canciones sueltas.
    fn fetch(&self, ids: &[&str]) -> Result<Vec<Track>> {
        let mut out = Vec::new();
        for part in ids.chunks(50) {
            out.extend(self.note(parse::panels(&self.read("music/get_queue", json!({ "videoIds": part }))?)));
        }
        Ok(out)
    }

    /// Algunas listas no dicen cuánto duran sus canciones.
    fn complete(&self, tracks: &mut [Track]) {
        let ids: Vec<&str> = tracks.iter().filter(|t| t.duration_ms == 0).filter_map(|t| t.id.as_deref()).collect();
        if ids.is_empty() {
            return;
        }
        let Ok(full) = self.fetch(&ids) else { return };
        let mut memo = lock(&self.memo);
        for t in tracks {
            if let Some(f) = full.iter().find(|f| f.uri == t.uri) {
                t.duration_ms = f.duration_ms;
                t.album = t.album.take().or_else(|| f.album.clone());
                memo.songs.insert(t.id.clone().unwrap_or_default(), t.clone());
            }
        }
    }

    /// Las que ya se conocen, sin preguntar. Conserva el orden.
    pub fn known(&self, uris: &[String]) -> Vec<Track> {
        let memo = lock(&self.memo);
        uris.iter().filter_map(|u| memo.songs.get(id_of(u)).filter(|t| t.duration_ms > 0).cloned()).collect()
    }

    pub fn tracks(&self, uris: &[String]) -> Result<Vec<Track>> {
        let known = self.known(uris);
        if known.len() == uris.len() {
            return Ok(known);
        }
        let found: HashMap<String, Track> = self.fetch(&uris.iter().map(|u| id_of(u)).collect::<Vec<_>>())?.into_iter().map(|t| (t.uri.clone(), t)).collect();
        Ok(uris.iter().filter_map(|u| found.get(u).cloned()).collect())
    }

    /// Nombre y canciones de una playlist, un álbum o un artista.
    pub fn context(&self, uri: &str) -> Result<(String, Vec<Track>)> {
        let id = id_of(uri);
        match uri.split(':').nth(1) {
            Some("album") => self.album(id).map(|(a, t)| (a.name, t)),
            Some("artist") => Ok((self.artist(id)?.name, self.artist_popular(id)?)),
            Some("playlist") => {
                let page = self.playlist(id)?;
                let mut out = Vec::new();
                self.playlist_tracks(id, &mut |mut t, _| {
                    out.append(&mut t);
                    true
                })?;
                Ok((page.name, out))
            }
            _ => Ok((String::new(), self.tracks(&[uri.to_owned()])?)),
        }
    }

    /// Música parecida para seguir cuando se acaba lo elegido.
    pub fn radio(&self, uri: &str) -> Result<Vec<Track>> {
        let id = id_of(uri);
        let v = self.read("next", json!({ "videoId": id, "playlistId": format!("RDAMVM{id}"), "isAudioOnly": true, "enablePersistentPlaylistPanel": true }))?;
        Ok(self.note(parse::panels(&v)).into_iter().filter(|t| t.uri != uri).collect())
    }
}

fn privacy(public: bool) -> &'static str {
    if public { "PUBLIC" } else { "PRIVATE" }
}

/// Mueve la fila `from` delante de la que está en `before` y dice cómo pedirlo.
fn move_action(rows: &mut Vec<(String, String)>, from: usize, before: usize) -> Option<Value> {
    let place = rows.get(from)?.1.clone();
    let mut action = json!({ "action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": place });
    // Sin siguiente, va al final.
    if let Some(next) = rows.get(before) {
        action["movedSetVideoIdSuccessor"] = Value::from(next.1.clone());
    }
    let row = rows.remove(from);
    rows.insert((if before > from { before - 1 } else { before }).min(rows.len()), row);
    Some(action)
}

fn most_heard(history: &[Track]) -> Vec<Artist> {
    let mut count: Vec<(usize, Artist)> = Vec::new();
    for a in history.iter().flat_map(|t| &t.artists).filter(|a| !a.uri.is_empty()) {
        match count.iter_mut().find(|c| c.1.uri == a.uri) {
            Some(c) => c.0 += 1,
            None => count.push((1, Artist { id: id_of(&a.uri).to_owned(), name: a.name.clone(), uri: a.uri.clone(), images: None })),
        }
    }
    count.sort_by_key(|c| std::cmp::Reverse(c.0));
    count.into_iter().map(|c| c.1).collect()
}

/// Insiste un poco ante cortes de red.
fn retry<T>(f: impl Fn() -> Result<T>) -> Result<T> {
    for wait in [500, 1500] {
        match f() {
            Err(e) if e.is::<Offline>() => std::thread::sleep(Duration::from_millis(wait)),
            r => return r,
        }
    }
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_like_the_web() {
        let rows = || ["a", "b", "c", "d"].map(|s| (s.to_owned(), s.to_uppercase())).to_vec();
        let order = |r: &[(String, String)]| r.iter().map(|r| r.0.as_str()).collect::<String>();
        let mut r = rows();
        assert_eq!(move_action(&mut r, 0, 2).unwrap()["movedSetVideoIdSuccessor"], "C");
        assert_eq!(order(&r), "bacd");
        let mut r = rows();
        assert!(move_action(&mut r, 1, 4).unwrap()["movedSetVideoIdSuccessor"].is_null(), "al final");
        assert_eq!(order(&r), "acdb");
        let mut r = rows();
        move_action(&mut r, 3, 0).unwrap();
        assert_eq!(order(&r), "dabc");
        assert!(move_action(&mut rows(), 9, 0).is_none());
    }

    #[test]
    fn ranks_artists_by_plays() {
        let song = |a: &[&str]| Track { artists: a.iter().map(|n| crate::api::ArtistRef { name: n.to_string(), uri: format!("youtube:artist:{n}") }).collect(), ..Default::default() };
        let list = most_heard(&[song(&["x"]), song(&["y", "z"]), song(&["y"])]);
        assert_eq!(list.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["y", "x", "z"]);
    }

    #[test]
    fn insists_only_when_offline() {
        let n = std::cell::Cell::new(0);
        let r = retry(|| { n.set(n.get() + 1); if n.get() < 2 { Err(Offline("x".into()).into()) } else { Ok(n.get()) } });
        assert_eq!(r.unwrap(), 2);
        n.set(0);
        assert!(retry(|| -> Result<()> { n.set(n.get() + 1); bail!("otro") }).is_err());
        assert_eq!(n.get(), 1);
    }
}
