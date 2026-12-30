//! Juntar Spotify y YouTube Music: de quién es cada cosa, y cómo se mezclan sus listas.

use crate::api::{ArtistRef, Artist, Paging, SearchResults, Track};
use crate::app::fold;
use crate::config::{Folder, Service};
use std::collections::HashMap;

/// De qué servicio es una dirección («spotify:track:…») o un identificador suelto. Los de Spotify
/// son siempre 22 letras y números; los de YouTube empiezan según lo que sean.
pub fn owner(what: &str) -> Service {
    let tube = match what.split_once(':') {
        Some((service, _)) => service == "youtube",
        None => {
            let plain = what.len() == 22 && what.bytes().all(|b| b.is_ascii_alphanumeric());
            !plain && ["PL", "VL", "RD", "LM", "OLAK", "UC", "MPRE", "MPLA", "FE", "SE"].iter().any(|p| what.starts_with(p))
        }
    };
    if tube { Service::Youtube } else { Service::Spotify }
}

/// Una de cada, empezando por `a`. Lo que sobre de la más larga va al final.
pub fn weave<T>(a: Vec<T>, b: Vec<T>) -> Vec<T> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    loop {
        match (a.next(), b.next()) {
            (None, None) => return out,
            (x, y) => out.extend(x.into_iter().chain(y)),
        }
    }
}

/// El título sin lo que cada servicio añade por su cuenta. Lo que distingue otra grabación
/// (en vivo, remix, acústica) se queda.
fn plain_title(title: &str) -> String {
    const EXTRA: [&str; 14] = [
        "feat", "ft", "with", "con", "official", "video oficial", "audio oficial", "oficial", "remaster", "explicit", "lyric", "letra", "visualizer", "audio",
    ];
    let title = fold(title);
    let mut kept = String::new();
    let mut rest = title.as_str();
    while let Some(at) = rest.find(['(', '[']) {
        let (before, inside) = rest.split_at(at);
        kept.push_str(before);
        let end = inside.find([')', ']']).map_or(inside.len(), |e| e + 1);
        let part = inside[1..end].trim_end_matches([')', ']']);
        let first = part.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
        let noise = EXTRA.iter().any(|x| if x.len() <= 4 { first == *x } else { part.contains(x) });
        if !noise {
            kept.push(' ');
            kept.push_str(part);
        }
        rest = &inside[end..];
    }
    kept.push_str(rest);
    // «Título - 2011 Remaster», «Título feat. Alguien»
    if let Some((name, tail)) = kept.clone().rsplit_once(" - ") {
        if tail.contains("remaster") {
            kept = name.to_owned();
        }
    }
    for mark in [" feat. ", " ft. ", " feat ", " ft "] {
        if let Some(at) = kept.find(mark) {
            kept.truncate(at);
        }
    }
    kept.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

fn plain_name(name: &str) -> String {
    fold(name).chars().filter(|c| c.is_alphanumeric()).collect()
}

/// ¿Comparten algún artista? YouTube a veces los da todos juntos en un solo nombre.
fn share_artist(a: &[ArtistRef], b: &[ArtistRef]) -> bool {
    let names = |l: &[ArtistRef]| {
        let mut out = Vec::new();
        for x in l {
            // Entero y por partes: hay grupos con «&» o «y» en el nombre.
            out.push(plain_name(&x.name));
            let parts = fold(&x.name).replace(" y ", ",").replace(" x ", ",").replace(" feat. ", ",").replace(['&', ';', '/'], ",");
            out.extend(parts.split(',').map(plain_name));
        }
        out.retain(|n| !n.is_empty());
        out
    };
    let (a, b) = (names(a), names(b));
    a.iter().any(|x| b.contains(x))
}

/// ¿Son la misma grabación? Ante la duda, no: es peor juntar dos distintas que verlas repetidas.
pub fn same_song(a: &Track, b: &Track) -> bool {
    a.duration_ms > 0
        && b.duration_ms > 0
        && a.duration_ms.abs_diff(b.duration_ms) <= 4000
        && share_artist(&a.artists, &b.artists)
        && {
            let t = plain_title(&a.name);
            !t.is_empty() && t == plain_title(&b.name)
        }
}

/// Junta en una las canciones que están en los dos servicios. Se queda la del preferido, que
/// recuerda a la otra en `twin`, en el sitio de la que salía antes.
pub fn pair(tracks: Vec<Track>, prefer: Service) -> Vec<Track> {
    let mut out: Vec<Track> = Vec::with_capacity(tracks.len());
    let mut by_title: HashMap<String, Vec<usize>> = HashMap::new();
    for t in tracks {
        if t.uri.is_empty() || t.is_episode() || t.is_local {
            out.push(t);
            continue;
        }
        let same = by_title.entry(plain_title(&t.name)).or_default();
        let mate = same.iter().copied().find(|i| {
            let o = &out[*i];
            o.twin.is_none() && t.twin.is_none() && owner(&o.uri) != owner(&t.uri) && same_song(o, &t)
        });
        match mate {
            Some(i) if owner(&t.uri) == prefer => {
                let old = std::mem::replace(&mut out[i], t);
                out[i].twin = Some(old.uri);
            }
            Some(i) => out[i].twin = Some(t.uri),
            None => {
                same.push(out.len());
                out.push(t);
            }
        }
    }
    out
}

/// Un artista que está en los dos sale una vez, con la ficha del primero que aparezca.
pub fn once_each(artists: Vec<Artist>) -> Vec<Artist> {
    let mut seen = std::collections::HashSet::new();
    artists.into_iter().filter(|a| seen.insert(plain_name(&a.name))).collect()
}

fn join<T>(a: Option<Paging<T>>, b: Option<Paging<T>>) -> Option<Paging<T>> {
    match (a, b) {
        (Some(a), Some(b)) => Some(Paging { items: weave(a.items, b.items), total: None, next: a.next.or(b.next) }),
        (a, b) => a.or(b),
    }
}

/// Resultados de los dos: primero uno de `a`, luego uno de `b`…
pub fn results(a: SearchResults, b: SearchResults, prefer: Service) -> SearchResults {
    let mut tracks = join(a.tracks, b.tracks);
    if let Some(t) = &mut tracks {
        t.items = pair(std::mem::take(&mut t.items), prefer);
    }
    SearchResults {
        tracks,
        albums: join(a.albums, b.albums),
        artists: join(a.artists, b.artists),
        playlists: join(a.playlists, b.playlists),
        shows: join(a.shows, b.shows),
        episodes: join(a.episodes, b.episodes),
        best: a.best.or(b.best),
    }
}

/// Las carpetas de los dos servicios juntas; las que se llaman igual son la misma.
pub fn join_folders(mut a: Vec<Folder>, b: Vec<Folder>) -> Vec<Folder> {
    for f in b {
        match a.iter_mut().find(|o| o.name == f.name) {
            Some(o) => o.items.extend(f.items),
            None => a.push(f),
        }
    }
    a
}

/// Al separar los servicios, cada carpeta se queda con lo suyo: (`of`, el otro). Una vacía va
/// con el que se sigue usando.
pub fn split_folders(folders: Vec<Folder>, of: Service) -> (Vec<Folder>, Vec<Folder>) {
    let (mut ours, mut theirs) = (Vec::new(), Vec::new());
    for f in folders {
        let (mine, other): (Vec<String>, Vec<String>) = f.items.into_iter().partition(|u| owner(u) == of);
        let part = |items| Folder { name: f.name.clone(), items, open: f.open };
        if !mine.is_empty() || other.is_empty() {
            ours.push(part(mine));
        }
        if !other.is_empty() {
            theirs.push(part(other));
        }
    }
    (ours, theirs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Service::{Spotify, Youtube};

    fn song(uri: &str, name: &str, artist: &str, secs: u64) -> Track {
        Track {
            uri: uri.into(),
            name: name.into(),
            artists: vec![ArtistRef { name: artist.into(), uri: String::new() }],
            duration_ms: secs * 1000,
            ..Default::default()
        }
    }

    #[test]
    fn knows_whose_it_is() {
        for id in ["spotify:track:x", "4uLU6hMCjMI75M1A2tKUQC", "PLabcdefghijABCDEFGHIJ", "UC1234567890abcdefghij", "", "lista-1"] {
            assert_eq!(owner(id), Spotify, "{id}");
        }
        for id in ["youtube:album:x", "PLabcdefghijklmnopqrstuvwxyz012345", "LM", "UCabcdefghijklmnopqrstuv", "MPREb_abcdefghijk", "RDCLAK5uy_abc", "OLAK5uy_abcdef"] {
            assert_eq!(owner(id), Youtube, "{id}");
        }
    }

    #[test]
    fn takes_turns() {
        assert_eq!(weave(vec![1, 3, 5, 6], vec![2, 4]), [1, 2, 3, 4, 5, 6]);
        assert_eq!(weave(vec![], vec![2, 4]), [2, 4]);
    }

    #[test]
    fn tells_the_same_song() {
        let a = song("spotify:track:1", "Canción de Prueba", "Lía", 200);
        let yes = ["Cancion de prueba", "Canción de Prueba (feat. Teo)", "Canción de Prueba [Official Video]", "Canción de Prueba - 2011 Remaster", "Canción de Prueba ft. Teo", "Canción de Prueba (Remastered 2009)"];
        for n in yes {
            assert!(same_song(&a, &song("youtube:track:1", n, "LÍA", 202)), "{n}");
        }
        for n in ["Canción de Prueba (En vivo)", "Canción de Prueba (Remix)", "Canción de Prueba - Acústica", "Otra", "Canción de Prueba (Instrumental)"] {
            assert!(!same_song(&a, &song("youtube:track:1", n, "Lía", 200)), "{n}");
        }
        assert!(!same_song(&a, &song("youtube:track:1", "Canción de Prueba", "Otro", 200)), "otro artista");
        assert!(!same_song(&a, &song("youtube:track:1", "Canción de Prueba", "Lía", 230)), "otra duración");
        assert!(!same_song(&a, &song("youtube:track:1", "Canción de Prueba", "Lía", 0)), "sin duración no se sabe");
        assert!(same_song(&a, &song("youtube:track:1", "Canción de Prueba", "Lía & Teo", 200)), "nombres juntos");
    }

    #[test]
    fn pairs_across_services_only() {
        let list = || vec![song("spotify:track:1", "Sol", "Lía", 100), song("youtube:track:1", "Sol", "Lía", 101), song("youtube:track:2", "Luna", "Lía", 90), song("youtube:track:3", "Luna", "Lía", 90)];
        let uris = |p| pair(list(), p).into_iter().map(|t| (t.uri, t.twin)).collect::<Vec<_>>();
        let s = |x: &str| x.to_owned();
        assert_eq!(uris(Spotify), [(s("spotify:track:1"), Some(s("youtube:track:1"))), (s("youtube:track:2"), None), (s("youtube:track:3"), None)]);
        assert_eq!(uris(Youtube)[0], (s("youtube:track:1"), Some(s("spotify:track:1"))));
        // Repetirlo (al cargar más) no cambia nada.
        let once = pair(list(), Youtube);
        assert_eq!(pair(once.clone(), Youtube).len(), once.len());
    }

    #[test]
    fn folders_come_and_go() {
        let f = |name: &str, items: &[&str]| Folder { name: name.into(), items: items.iter().map(|s| s.to_string()).collect(), open: true };
        let (a, b) = (vec![f("Gym", &["spotify:playlist:1"]), f("Vacía", &[])], vec![f("Gym", &["youtube:playlist:2"]), f("Viaje", &["youtube:playlist:3"])]);
        let both = join_folders(a.clone(), b.clone());
        assert_eq!(both.iter().map(|f| f.items.len()).collect::<Vec<_>>(), [2, 0, 1]);
        assert_eq!(split_folders(both, Spotify), (a, b));
    }
}
