//! Teclas multimedia del teclado y panel de reproducción de Windows (SMTC).

use crate::app::NowPlaying;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig, SeekDirection,
};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

pub enum MediaKey {
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
    Seek(u64),
    /// Desplazamiento relativo en milisegundos.
    SeekBy(i64),
}

pub struct Media {
    controls: MediaControls,
    rx: Receiver<MediaKey>,
    last: (String, bool),
}

impl Media {
    /// `None` si el sistema no lo permite; la app funciona igual sin ello.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let hwnd = match cc.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
            _ => None,
        };
        let mut controls =
            MediaControls::new(PlatformConfig { dbus_name: "micromusic", display_name: "MicroMusic", hwnd }).ok()?;
        let (tx, rx) = channel();
        let ctx = cc.egui_ctx.clone();
        controls
            .attach(move |e| {
                let key = match e {
                    MediaControlEvent::Play => MediaKey::Play,
                    MediaControlEvent::Pause | MediaControlEvent::Stop => MediaKey::Pause,
                    MediaControlEvent::Toggle => MediaKey::Toggle,
                    MediaControlEvent::Next => MediaKey::Next,
                    MediaControlEvent::Previous => MediaKey::Prev,
                    MediaControlEvent::SetPosition(MediaPosition(p)) => MediaKey::Seek(p.as_millis() as u64),
                    MediaControlEvent::Seek(d) => {
                        MediaKey::SeekBy(if matches!(d, SeekDirection::Forward) { 10_000 } else { -10_000 })
                    }
                    _ => return,
                };
                let _ = tx.send(key);
                ctx.request_repaint();
            })
            .ok()?;
        Some(Self { controls, rx, last: (String::new(), false) })
    }

    pub fn poll(&self) -> Vec<MediaKey> {
        self.rx.try_iter().collect()
    }

    /// Avisa a Windows de lo que suena (solo cuando cambia).
    pub fn update(&mut self, now: &NowPlaying) {
        if now.uri.is_empty() || (self.last.0 == now.uri && self.last.1 == now.playing) {
            return;
        }
        if self.last.0 != now.uri {
            let _ = self.controls.set_metadata(MediaMetadata {
                title: Some(&now.title),
                artist: Some(&now.artists),
                album: Some(&now.album),
                cover_url: now.cover.as_deref(),
                duration: Some(Duration::from_millis(now.duration_ms)),
            });
        }
        let progress = Some(MediaPosition(Duration::from_millis(now.position())));
        let _ = self.controls.set_playback(if now.playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        });
        self.last = (now.uri.clone(), now.playing);
    }
}
