//! Prueba de extremo a extremo, sin interfaz: entrar, pedir una canción y que suene.
//! No escribe nada de la sesión ni las direcciones del sonido.

use super::{decode::Decoder, login, player::Player, session::{Client, Session}, source::Remote};
use crate::wasapi;
use anyhow::{anyhow, Result};
use std::time::{Duration, Instant};

pub fn run(id: &str, secs: f32, volume: f32) -> Result<()> {
    let t = Instant::now();
    let say = |what: &str| println!("[{:>6.2} s] {what}", t.elapsed().as_secs_f32());
    let session = match Session::load() {
        Some(s) => s,
        None => {
            say("esperando a que entres en la ventana de Google");
            let Some(s) = login::ask()? else { return Ok(say("ventana cerrada sin entrar")) };
            s.save()?;
            say("sesión recibida y guardada cifrada");
            s
        }
    };
    let client = Client::connect(session)?;
    say(&format!("conectado (web {})", client.site.version));
    let agent = client.agent.clone();
    let player = Player::default();
    player.warm_up(&client)?;
    say("reproductor preparado");
    let s = player.resolve(&client, id)?;
    say(&format!("sonido encontrado: formato {}, {} kbps, {:.1} MB", s.itag, s.kbps, s.size as f32 / 1e6));
    let mut d = Decoder::open(Remote::open(s.url, s.size, agent))?;
    say(&format!("empieza a sonar ({} Hz)", d.rate));
    wasapi::init();
    let out = wasapi::Output::at(d.rate)?;
    let (mut buf, mut total, mut peak) = (Vec::new(), 0usize, 0.0f32);
    while (total as f32) < secs * d.rate as f32 {
        buf.clear();
        if !d.next(&mut buf)? {
            break;
        }
        peak = buf.iter().flatten().fold(peak, |a, x| a.max(x.abs()));
        buf.iter_mut().flatten().for_each(|x| *x *= volume);
        while out.pending()? > d.rate / 10 {
            std::thread::sleep(Duration::from_millis(10));
        }
        out.write(&buf)?;
        total += buf.len();
    }
    say(&format!("sonaron {:.1} s, pico {peak:.2}", total as f32 / d.rate as f32));
    let from = Instant::now();
    d.seek(90_000)?;
    buf.clear();
    d.next(&mut buf)?;
    say(&format!("salto al minuto 1:30 en {} ms", from.elapsed().as_millis()));
    Ok(())
}

/// Guarda respuestas de verdad para mirar su forma: `endpoint|cuerpo JSON|archivo` por línea.
pub fn dump(list: &str) -> Result<()> {
    let client = Client::connect(Session::load().ok_or_else(|| anyhow::anyhow!("sin sesión"))?)?;
    for line in std::fs::read_to_string(list)?.lines().filter(|l| !l.trim().is_empty()) {
        let p: Vec<&str> = line.splitn(3, '|').collect();
        match client.post(p[0], serde_json::from_str(p[1])?) {
            Ok(v) => {
                let text = v.to_string();
                println!("{} {} KB", p[2], text.len() / 1024);
                std::fs::write(p[2], text)?;
            }
            Err(e) => println!("{}: {e}", p[2]),
        }
    }
    Ok(())
}

/// Repasa la biblioteca y el reproductor con la cuenta guardada, sin cambiar nada en ella y en
/// silencio. Escribe solo cantidades y tiempos.
pub fn review() -> Result<()> {
    use super::catalog::Catalog;
    use super::engine::{Engine, Request};
    use crate::soloist::{SoloistCommand as Do, SoloistEvent as Event};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let c = Arc::new(Catalog::new(Session::load().ok_or_else(|| anyhow!("No hay sesión"))?));
    let clock = std::cell::Cell::new(Instant::now());
    let say = |what: &str, n: String| println!("{:>6} ms  {what}: {n}", clock.replace(Instant::now()).elapsed().as_millis());
    let whole = |t: &[crate::api::Track]| {
        let ok = t.iter().filter(|t| t.duration_ms > 0 && !t.name.is_empty() && !t.artists.is_empty() && t.cover(64).is_some()).count();
        format!("{} canciones, {ok} completas, {} con álbum", t.len(), t.iter().filter(|t| t.album.is_some()).count())
    };
    c.me()?;
    say("cuenta", "ok".into());
    let lists = c.my_playlists()?;
    say("playlists", format!("{}, {} propias, {} con total", lists.len(), lists.iter().filter(|p| !p.owner.id.is_empty() && Some(&p.owner.id) != p.owner.display_name.as_ref()).count(), lists.iter().filter(|p| p.total().is_some()).count()));
    let albums = c.saved_albums()?;
    say("álbumes", format!("{}, {} con año y artista", albums.len(), albums.iter().filter(|a| a.release_date.is_some() && !a.artists.is_empty()).count()));
    say("artistas", c.followed_artists()?.len().to_string());
    let history = c.history()?;
    say("historial", whole(&history));
    say("artistas del historial", { let a = c.top_artists()?; format!("{}, {} con foto", a.len(), a.iter().filter(|a| a.images.is_some()).count()) });
    say("propuestas", c.suggestions()?.len().to_string());
    let mut liked = Vec::new();
    let mut pages = 0;
    c.liked_tracks(&mut |mut t, _| { liked.append(&mut t); pages += 1; true })?;
    say("me gusta", format!("{} en {pages} páginas", whole(&liked)));
    if let Some(p) = lists.first() {
        let q = c.playlist(&p.id)?;
        let mut n = 0;
        c.playlist_tracks(&p.id, &mut |t, _| { n += t.len(); true })?;
        say("primera playlist", format!("{n} de {:?}", q.total()));
    }
    if let Some(a) = albums.first() {
        let (a, t) = c.album(a.id.as_deref().unwrap_or(""))?;
        say("primer álbum", format!("{}, artista {}, portada {}", whole(&t), !a.artists.is_empty(), a.images.is_some_and(|i| !i.is_empty())));
    }
    if let Some(a) = history.iter().flat_map(|t| &t.artists).find(|a| !a.uri.is_empty()) {
        let id = a.uri.rsplit(':').next().unwrap_or("");
        c.artist(id)?;
        say("artista", format!("{}; {} discos", whole(&c.artist_popular(id)?), c.artist_albums(id)?.len()));
    }
    let r = c.search("bachata", "track,artist,album,playlist,show,episode", false)?;
    say("buscar todo", format!("{} / {} / {} / {} / mejor {}", r.tracks.map_or(0, |p| p.items.len()), r.artists.map_or(0, |p| p.items.len()), r.albums.map_or(0, |p| p.items.len()), r.playlists.map_or(0, |p| p.items.len()), r.best.is_some()));
    let one = c.search("bachata", "track", false)?.tracks.ok_or_else(|| anyhow!("sin canciones"))?;
    let two = c.search("bachata", "track", true)?.tracks.map_or(0, |p| p.items.len());
    say("buscar canciones", format!("{}; siguen {two}", whole(&one.items)));
    let uris: Vec<String> = one.items.iter().map(|t| t.uri.clone()).collect();
    say("guardadas", c.are_saved(&uris)?.len().to_string());
    say("radio", whole(&c.radio(&uris[0])?));
    c.warm_up()?;
    say("reproductor listo", String::new());

    // En silencio: volumen 0.
    let (tx, rx) = std::sync::mpsc::channel();
    let audio = crate::audio::Audio::new();
    let e = Engine::start(&crate::api::Api::youtube(c.clone()), c.clone(), audio.direct(), 0, true, tx, || {});
    let until = |what: &str, ok: &dyn Fn(&Event) -> bool| -> Result<()> {
        let end = Instant::now() + Duration::from_secs(20);
        while let Ok(ev) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if let Event::Error(m) = &ev {
                println!("           aviso: {m}");
            }
            if ok(&ev) {
                say(what, "ok".into());
                return Ok(());
            }
        }
        Err(anyhow!("{what}: no llegó"))
    };
    let playing = |e: &Event| matches!(e, Event::Status(s) if s == "playing");
    clock.set(Instant::now());
    e.load(Request { uris: uris.clone(), offset: Some(uris[1].clone()), ..Default::default() });
    until("suena la elegida", &playing)?;
    e.send(Do::Seek(60_000));
    until("salta a 1:00", &|e| matches!(e, Event::Position { position_ms, .. } if *position_ms >= 60_000))?;
    until("vuelve a sonar", &playing)?;
    (0..3).for_each(|_| e.send(Do::Next));
    let fifth = uris[4].clone();
    until("tres veces siguiente", &|e| matches!(e, Event::Track(t) if t.uri == fifth))?;
    until("suena", &playing)?;
    let length = one.items[4].duration_ms;
    e.send(Do::Seek(length - 9_000));
    until("cerca del final", &playing)?;
    let sixth = uris[5].clone();
    until("pasa sola a la siguiente", &|e| matches!(e, Event::Track(t) if t.uri == sixth))?;
    until("sin esperar", &|e| matches!(e, Event::Status(_)))?;
    e.send(Do::Pause);
    until("pausa", &|e| matches!(e, Event::Status(s) if s == "paused"))?;
    e.send(Do::Play(None));
    until("sigue", &playing)?;
    if let Some(p) = lists.first() {
        e.load(Request { context: Some(p.uri.clone()), shuffle: Some(true), ..Default::default() });
        until("playlist en aleatorio", &playing)?;
    }
    e.load(Request { uris: vec![uris[0].clone()], shuffle: Some(false), ..Default::default() });
    until("una sola", &playing)?;
    e.send(Do::Next);
    until("sigue con la radio", &|e| matches!(e, Event::Track(t) if t.uri != uris[0]))?;
    until("suena la radio", &playing)?;
    drop(e);
    say("cerrado", "ok".into());
    Ok(())
}
