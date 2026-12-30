//! De las respuestas de la web de YouTube Music a los modelos de la app.
//!
//! Sus respuestas describen la pantalla, no los datos: una canción es una fila con columnas de
//! texto. Lo que cada texto significa se sabe por adónde enlaza.

use crate::api::{AlbumRef, Artist, ArtistRef, Best, Image, Playlist, Track};
use anyhow::Result;
use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

/// Relleno que aquí no sirve y ocupa más que lo demás: se descarta al leer.
const NOISE: [&str; 12] = [
    "trackingParams", "clickTrackingParams", "loggingContext", "responseContext", "frameworkUpdates", "accessibility", "accessibilityData",
    "commandMetadata", "overlay", "serviceEndpoint", "feedbackEndpoint", "queueNavigationEndpoint",
];

/// Lee una respuesta sin el relleno.
pub fn read(from: impl std::io::Read) -> Result<Value> {
    Ok(serde_json::from_reader::<_, Clean>(std::io::BufReader::new(from))?.0)
}

struct Clean(Value);

impl<'de> Deserialize<'de> for Clean {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Pick;
        impl<'de> Visitor<'de> for Pick {
            type Value = Clean;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Clean, E> {
                Ok(Clean(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Clean, E> {
                Ok(Clean(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Clean, E> {
                Ok(Clean(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Clean, E> {
                Ok(Clean(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> Result<Clean, E> {
                Ok(Clean(v.into()))
            }
            fn visit_string<E>(self, v: String) -> Result<Clean, E> {
                Ok(Clean(v.into()))
            }
            fn visit_unit<E>(self) -> Result<Clean, E> {
                Ok(Clean(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Clean, A::Error> {
                let mut out = Vec::new();
                while let Some(Clean(v)) = a.next_element()? {
                    out.push(v);
                }
                Ok(Clean(out.into()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Clean, A::Error> {
                let mut out = serde_json::Map::new();
                while let Some(k) = a.next_key::<String>()? {
                    if NOISE.contains(&k.as_str()) {
                        a.next_value::<IgnoredAny>()?;
                    } else {
                        out.insert(k, a.next_value::<Clean>()?.0);
                    }
                }
                Ok(Clean(out.into()))
            }
        }
        d.deserialize_any(Pick)
    }
}

/// Todos los valores guardados con esa clave, a cualquier profundidad.
pub fn all<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    fn walk<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
        match v {
            Value::Object(m) => m.iter().for_each(|(k, v)| {
                if k == key {
                    out.push(v);
                }
                walk(v, key, out);
            }),
            Value::Array(a) => a.iter().for_each(|v| walk(v, key, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, key, &mut out);
    out
}

pub fn first<'a>(v: &'a Value, key: &str) -> &'a Value {
    all(v, key).into_iter().next().unwrap_or(&Value::Null)
}

fn runs(v: &Value) -> impl Iterator<Item = &Value> {
    v["runs"].as_array().into_iter().flatten()
}

pub fn text(v: &Value) -> String {
    match v["simpleText"].as_str() {
        Some(s) => s.to_owned(),
        None => runs(v).filter_map(|r| r["text"].as_str()).collect(),
    }
}

/// Adónde lleva un texto: (identificador, tipo de página).
fn link(v: &Value) -> Option<(&str, &str)> {
    let b = &v["navigationEndpoint"]["browseEndpoint"];
    let kind = b["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]["pageType"].as_str().unwrap_or("");
    Some((b["browseId"].as_str()?, kind.trim_start_matches("MUSIC_PAGE_TYPE_")))
}

/// La dirección con la que la app conoce una página de YouTube Music.
pub fn uri_of(browse: &str) -> Option<String> {
    match browse {
        b if b.starts_with("MPREb") => Some(format!("youtube:album:{b}")),
        b if b.starts_with("UC") => Some(format!("youtube:artist:{b}")),
        b => b.strip_prefix("VL").map(|id| format!("youtube:playlist:{id}")),
    }
}

/// "3:45" o "1:02:03", en milisegundos.
fn duration(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    parts.iter().try_fold(0, |t, p| (p.len() <= 2).then(|| p.parse::<u64>().ok())?.map(|n| t * 60 + n)).map(|s| s * 1000)
}

/// Las miniaturas de una fila. Google sirve las suyas en cualquier tamaño: solo hay que pedirlo.
pub fn images(v: &Value) -> Vec<Image> {
    let list = first(v, "thumbnails").as_array().cloned().unwrap_or_default();
    let of = |url: &str, width: Option<u32>| Image { url: url.to_owned(), width };
    let Some(url) = list.last().and_then(|t| t["url"].as_str()) else { return Vec::new() };
    if let Some((base, size)) = url.rsplit_once('=').filter(|(_, s)| s.starts_with('w') && s.contains("-h")) {
        let rest = size.splitn(3, '-').nth(2).map(|r| format!("-{r}")).unwrap_or_default();
        return [120, 226, 544].map(|n| of(&format!("{base}=w{n}-h{n}{rest}"), Some(n))).into();
    }
    let full = |u: &str| if u.starts_with("//") { format!("https:{u}") } else { u.to_owned() };
    list.iter().filter_map(|t| Some(of(&full(t["url"].as_str()?), t["width"].as_u64().map(|w| w as u32)))).collect()
}

/// ¿Tiene «me gusta»? Unas filas lo dicen y otras solo ofrecen el botón de lo contrario.
fn liked(item: &Value) -> Option<bool> {
    if let Some(s) = first(item, "likeStatus").as_str() {
        return Some(s == "LIKE");
    }
    all(item, "defaultServiceEndpoint").into_iter().find_map(|e| e["likeEndpoint"]["status"].as_str()).map(|next| next != "LIKE")
}

/// Una canción y lo que YouTube Music cuenta de ella además.
pub struct Song {
    pub track: Track,
    pub liked: Option<bool>,
    /// Identifica su sitio dentro de una playlist, para moverla o quitarla.
    pub place: Option<String>,
}

fn song(id: &str, name: String, lines: &[&Value], item: &Value) -> Song {
    let (mut artists, mut album, mut ms, mut plain) = (Vec::new(), None, 0, Vec::new());
    for r in lines.iter().flat_map(|l| runs(l)) {
        let t = r["text"].as_str().unwrap_or("");
        match link(r) {
            Some((b, "ALBUM")) => album = Some((b.to_owned(), t.to_owned())),
            Some((b, "ARTIST" | "USER_CHANNEL")) => artists.push(ArtistRef { name: artist_name(t), uri: format!("youtube:artist:{b}") }),
            _ => match duration(t) {
                Some(d) => ms = d,
                None => plain.push(t),
            },
        }
    }
    if artists.is_empty() {
        // Sin enlace: es el primer texto que no sea el tipo ni las reproducciones.
        let is_name = |t: &&&str| !t.trim().is_empty() && !["•", "Canción", "Vídeo", "Video"].contains(&t.trim()) && !t.contains("reproducciones") && !t.contains("visualizaciones");
        artists.extend(plain.iter().find(is_name).map(|t| ArtistRef { name: artist_name(t.trim()), uri: String::new() }));
    }
    let images = images(&item["thumbnail"]);
    let images = (!images.is_empty()).then_some(images);
    let track = Track {
        id: Some(id.to_owned()),
        name,
        uri: format!("youtube:track:{id}"),
        duration_ms: ms,
        artists,
        album: album.map(|(b, name)| AlbumRef { uri: format!("youtube:album:{b}"), id: Some(b), name, images: images.clone(), ..Default::default() }),
        explicit: all(&item["badges"], "iconType").iter().any(|i| *i == "MUSIC_EXPLICIT_BADGE"),
        images,
        ..Default::default()
    };
    Song { track, liked: liked(item), place: item["playlistItemData"]["playlistSetVideoId"].as_str().or(item["playlistSetVideoId"].as_str()).map(str::to_owned) }
}

/// `musicResponsiveListItemRenderer`: la fila normal de una lista.
fn row(item: &Value) -> Option<Song> {
    // Las que ya no están disponibles no traen con qué reproducirlas.
    let id = item["playlistItemData"]["videoId"].as_str()?;
    if item["musicItemRendererDisplayPolicy"] == "MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT" {
        return None;
    }
    let mut lines: Vec<&Value> = all(&item["flexColumns"], "text").into_iter().filter(|t| t["runs"].is_array()).collect();
    if lines.is_empty() {
        return None;
    }
    let name = text(lines.remove(0));
    lines.extend(all(&item["fixedColumns"], "text"));
    Some(song(id, name, &lines, item))
}

/// `playlistPanelVideoRenderer`: una canción en la cola de la web.
fn panel(item: &Value) -> Option<Song> {
    Some(song(item["videoId"].as_str()?, text(&item["title"]), &[&item["longBylineText"], &item["lengthText"]], item))
}

pub fn songs(v: &Value) -> Vec<Song> {
    all(v, "musicResponsiveListItemRenderer").into_iter().filter_map(row).collect()
}

/// La cola trae a veces la canción y, aparte, su videoclip: vale la canción.
pub fn panels(v: &Value) -> Vec<Song> {
    let from = if let Some(a) = v["queueDatas"].as_array() { a } else { first(v, "playlistPanelRenderer")["contents"].as_array().map_or(&[] as &[Value], |a| a) };
    let of = |q: &Value| {
        let main = first(q, "primaryRenderer");
        panel(first(if main.is_null() { q } else { main }, "playlistPanelVideoRenderer"))
    };
    from.iter().filter_map(of).collect()
}

/// Una tarjeta o fila que abre otra página.
pub struct Page {
    pub id: String,
    pub uri: String,
    pub title: String,
    pub line: Value,
    pub images: Vec<Image>,
    /// La playlist es del usuario.
    pub own: bool,
}

impl Page {
    fn new(browse: &str, title: String, line: &Value, item: &Value, thumb: &Value) -> Option<Self> {
        let uri = uri_of(browse)?;
        let own = all(&item["menu"], "iconType").iter().any(|i| *i == "DELETE");
        Some(Self { id: uri.rsplit(':').next()?.to_owned(), uri, title, line: line.clone(), images: images(thumb), own })
    }

    fn parts(&self) -> Vec<String> {
        text(&self.line).split(" • ").map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect()
    }

    fn artists(&self) -> Vec<ArtistRef> {
        let of = |r: &Value| match link(r) {
            Some((b, "ARTIST" | "USER_CHANNEL")) => Some(ArtistRef { name: artist_name(r["text"].as_str()?), uri: format!("youtube:artist:{b}") }),
            _ => None,
        };
        runs(&self.line).filter_map(of).collect()
    }

    pub fn album(self) -> Option<AlbumRef> {
        if !self.uri.starts_with("youtube:album:") {
            return None;
        }
        let parts = self.parts();
        let year = parts.iter().find(|p| p.len() == 4 && p.chars().all(|c| c.is_ascii_digit())).cloned();
        let single = parts.iter().any(|p| p == "Single" || p == "Sencillo" || p == "EP");
        Some(AlbumRef { artists: self.artists(), release_date: year, album_type: single.then(|| "single".into()), id: Some(self.id), name: self.title, uri: self.uri, images: Some(self.images) })
    }

    pub fn artist(self) -> Option<Artist> {
        self.uri.starts_with("youtube:artist:").then(|| Artist { id: self.id, name: artist_name(&self.title), uri: self.uri, images: Some(self.images) })
    }

    /// `me` es como se llama el usuario en las que son suyas.
    pub fn playlist(self, me: &str) -> Option<Playlist> {
        if !self.uri.starts_with("youtube:playlist:") {
            return None;
        }
        let parts: Vec<String> = self.parts().into_iter().filter(|p| !["Lista de reproducción", "Playlist"].contains(&p.as_str())).collect();
        let count = parts.iter().find(|p| p.ends_with("canciones") || p.ends_with("canción") || p.ends_with("pistas")).and_then(|p| number(p));
        let mut p = Playlist { id: self.id, name: self.title, uri: self.uri, images: Some(self.images), ..Default::default() };
        p.owner.display_name = parts.into_iter().next();
        p.owner.id = if self.own { me.to_owned() } else { p.owner.display_name.clone().unwrap_or_default() };
        p.items = Some(crate::api::CountRef { total: count });
        Some(p)
    }
}

/// "1.234 canciones" → 1234.
pub fn number(s: &str) -> Option<u32> {
    let word = s.split(char::is_whitespace).next()?;
    word.chars().filter(char::is_ascii_digit).collect::<String>().parse().ok()
}

/// Tarjetas y filas que abren páginas, en el orden de la pantalla.
pub fn pages(v: &Value) -> Vec<Page> {
    let cards = all(v, "musicTwoRowItemRenderer").into_iter().filter_map(|c| {
        let (id, _) = link(c)?;
        Page::new(id, text(&c["title"]), &c["subtitle"], c, &c["thumbnailRenderer"])
    });
    let rows = all(v, "musicResponsiveListItemRenderer").into_iter().filter_map(|r| {
        let (id, _) = link(r)?;
        let lines: Vec<&Value> = all(&r["flexColumns"], "text").into_iter().filter(|t| t["runs"].is_array()).collect();
        Page::new(id, text(lines.first()?), lines.get(1).unwrap_or(&&Value::Null), r, &r["thumbnail"])
    });
    cards.chain(rows).collect()
}

/// Lo que la búsqueda pone en grande.
pub fn best(v: &Value) -> Option<Best> {
    let c = first(v, "musicCardShelfRenderer");
    let run = &c["title"]["runs"][0];
    let uri = match link(run) {
        Some((id, _)) => uri_of(id)?,
        None => format!("youtube:track:{}", run["navigationEndpoint"]["watchEndpoint"]["videoId"].as_str()?),
    };
    let detail: Vec<String> = text(&c["subtitle"]).split(" • ").map(|s| s.trim().to_owned()).filter(|s| !s.is_empty() && !s.contains("usuarios") && !s.contains("visualizaciones") && duration(s).is_none()).take(2).collect();
    let image = crate::api::pick_image(&Some(images(&c["thumbnail"])), 200);
    Some(Best { title: text(&c["title"]), detail: detail.join(" · "), image, uri })
}

/// Con qué se pide el resto de una lista.
pub fn more(v: &Value) -> Option<String> {
    let old = first(v, "nextContinuationData")["continuation"].as_str();
    let new = || all(v, "continuationItemRenderer").into_iter().filter_map(|c| first(c, "continuationCommand")["token"].as_str()).last();
    old.or_else(new).map(str::to_owned)
}

/// Los canales que YouTube crea solo para un artista se llaman «Fulano - Tema» (o «Topic»).
pub fn artist_name(name: &str) -> String {
    [" - Tema", " - Topic"].iter().find_map(|s| name.strip_suffix(s)).unwrap_or(name).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn to(id: &str, kind: &str) -> Value {
        json!({ "browseEndpoint": { "browseId": id, "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": { "pageType": format!("MUSIC_PAGE_TYPE_{kind}") } } } })
    }

    fn column(runs: Value) -> Value {
        json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": runs } } })
    }

    #[test]
    fn cleans_artist_names() {
        assert_eq!((artist_name("Mora - Tema").as_str(), artist_name("Tema").as_str()), ("Mora", "Tema"));
    }

    #[test]
    fn reads_a_song() {
        let v = json!([{ "musicResponsiveListItemRenderer": {
            "playlistItemData": { "videoId": "abc", "playlistSetVideoId": "S1" },
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [{ "url": "https://lh3.googleusercontent.com/x=w60-h60-l90-rj", "width": 60 }] } } },
            "badges": [{ "musicInlineBadgeRenderer": { "icon": { "iconType": "MUSIC_EXPLICIT_BADGE" } } }],
            "menu": { "x": { "defaultServiceEndpoint": { "likeEndpoint": { "status": "INDIFFERENT" } } } },
            "flexColumns": [
                column(json!([{ "text": "Tema", "navigationEndpoint": { "watchEndpoint": {} } }])),
                column(json!([{ "text": "Ana", "navigationEndpoint": to("UC1", "ARTIST") }, { "text": " y " }, { "text": "Luis", "navigationEndpoint": to("UC2", "ARTIST") },
                    { "text": " • " }, { "text": "Disco", "navigationEndpoint": to("MPREb_1", "ALBUM") }, { "text": " • " }, { "text": "1:02:03" }])),
                { "musicResponsiveListItemFlexColumnRenderer": { "text": {} } },
            ],
        } }]);
        let s = songs(&v).remove(0);
        let t = &s.track;
        assert_eq!((t.name.as_str(), t.uri.as_str(), t.duration_ms, t.explicit), ("Tema", "youtube:track:abc", 3_723_000, true));
        assert_eq!(crate::api::artist_names(&t.artists), "Ana, Luis");
        assert_eq!(t.album.as_ref().unwrap().uri, "youtube:album:MPREb_1");
        assert_eq!(t.cover(200).unwrap(), "https://lh3.googleusercontent.com/x=w226-h226-l90-rj");
        assert_eq!((s.liked, s.place.as_deref()), (Some(true), Some("S1")), "ofrece quitarlo: ya lo tiene");
    }

    #[test]
    fn skips_what_cannot_play_and_finds_plain_names() {
        let row = |extra: Value| {
            let mut r = json!({ "flexColumns": [column(json!([{ "text": "T" }])), column(json!([{ "text": "Vídeo" }, { "text": " • " }, { "text": "Grupo" }, { "text": " • " }, { "text": "3 M de visualizaciones" }]))] });
            extra.as_object().unwrap().iter().for_each(|(k, v)| r[k] = v.clone());
            json!({ "musicResponsiveListItemRenderer": r })
        };
        let gone = json!({ "playlistItemData": { "videoId": "x" }, "musicItemRendererDisplayPolicy": "MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT" });
        let v = json!([row(json!({})), row(gone), row(json!({ "playlistItemData": { "videoId": "y" } }))]);
        let s = songs(&v);
        assert_eq!((s.len(), s[0].track.artists[0].name.as_str()), (1, "Grupo"));
    }

    #[test]
    fn prefers_the_song_to_its_video() {
        let one = |id: &str| json!({ "playlistPanelVideoRenderer": { "videoId": id, "title": { "runs": [{ "text": id }] }, "lengthText": { "runs": [{ "text": "3:00" }] } } });
        let v = json!({ "queueDatas": [
            { "content": { "playlistPanelVideoWrapperRenderer": { "counterpart": [{ "counterpartRenderer": one("video") }], "primaryRenderer": one("song") } } },
            { "content": one("plain") },
        ] });
        let ids: Vec<String> = panels(&v).into_iter().filter_map(|s| s.track.id).collect();
        assert_eq!(ids, ["song", "plain"]);
    }

    #[test]
    fn reads_pages() {
        let card = |id: &str, kind: &str, line: Value| json!({ "musicTwoRowItemRenderer": { "title": { "runs": [{ "text": "N" }] }, "navigationEndpoint": to(id, kind), "subtitle": { "runs": line } } });
        let v = json!([
            card("MPREb_9", "ALBUM", json!([{ "text": "Single" }, { "text": " • " }, { "text": "Ana", "navigationEndpoint": to("UC1", "ARTIST") }, { "text": " • " }, { "text": "2024" }])),
            card("VLPL7", "PLAYLIST", json!([{ "text": "Ana" }, { "text": " • " }, { "text": "1.234 canciones" }])),
        ]);
        let mut p = pages(&v).into_iter();
        let a = p.next().unwrap().album().unwrap();
        assert_eq!((a.release_date.as_deref(), a.album_type.as_deref(), a.artists[0].uri.as_str()), (Some("2024"), Some("single"), "youtube:artist:UC1"));
        let l = p.next().unwrap().playlist("yo").unwrap();
        assert_eq!((l.id.as_str(), l.owner.display_name.as_deref(), l.total()), ("PL7", Some("Ana"), Some(1234)));
        assert_eq!(uri_of("FEmusic_home"), None);
    }

    #[test]
    fn drops_the_noise() {
        let v = read(&br#"{"a":[1,-2,0.5,true,null,"x"],"overlay":{"z":[1]},"b":{"trackingParams":"t","c":"d"}}"#[..]).unwrap();
        assert_eq!(v, json!({ "a": [1, -2, 0.5, true, null, "x"], "b": { "c": "d" } }));
        assert!(read(&b"<html>"[..]).is_err());
    }

    #[test]
    fn finds_the_rest_of_a_list() {
        assert_eq!(more(&json!({ "a": { "nextContinuationData": { "continuation": "t" } } })).as_deref(), Some("t"));
        let new = |t: &str| json!({ "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": t } } } });
        assert_eq!(more(&json!([new("1"), new("2")])).as_deref(), Some("2"));
        assert_eq!(more(&json!({ "reloadContinuationData": { "continuation": "x" } })), None);
    }
}
