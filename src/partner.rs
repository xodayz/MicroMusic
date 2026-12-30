//! Soloist visto desde la cola común (ver `youtube::engine`). Cuando se juntan los servicios, la
//! cola la lleva MicroMusic y Soloist solo toca lo que se le pide, canción a canción.
//!
//! Aquí se sabe qué tiene cargado, por dónde va y si ya empezó lo último que se le pidió.

use crate::soloist::{Entity, SoloistCommand as Do, SoloistEvent as Event};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// Si no empieza en este tiempo, se da por perdida.
const PATIENCE: Duration = Duration::from_secs(12);
/// Tras mandarle callar puede asomar todavía la canción que iba a poner él.
const HUSH: Duration = Duration::from_secs(3);

/// Lo que cuenta Soloist, traducido a lo que le importa a la cola.
#[derive(Debug, PartialEq)]
pub enum Heard {
    Nothing,
    /// Empezó lo que se le pidió.
    Started,
    /// Pasó a otra canción por su cuenta; `at` es por dónde iba la anterior.
    Changed { uri: String, at: u64 },
    /// Suena, está parado o va por otro sitio.
    Playing,
    Paused,
    /// Otro dispositivo se quedó con la música.
    Gone,
}

pub struct Partner {
    to: Sender<Do>,
    pub ready: bool,
    pub active: bool,
    /// Lo que tiene cargado, por dónde iba en `since` y si avanza.
    now: String,
    at: u64,
    since: Instant,
    running: bool,
    /// Lo que se le ha pedido y aún no suena.
    asked: Option<(String, u64, Instant)>,
    /// La siguiente, ya en su propia cola para entrar sin hueco.
    pub queued: Option<String>,
    hushed: Option<Instant>,
    own_order: bool,
}

impl Partner {
    pub fn new(to: Sender<Do>) -> Self {
        Self {
            to,
            ready: false,
            active: false,
            now: String::new(),
            at: 0,
            since: Instant::now(),
            running: false,
            asked: None,
            queued: None,
            hushed: None,
            own_order: false,
        }
    }

    pub fn send(&self, c: Do) {
        let _ = self.to.send(c);
    }

    pub fn has(&self, uri: &str) -> bool {
        self.asked.is_none() && self.now == uri
    }

    pub fn waiting(&self) -> bool {
        self.asked.is_some()
    }

    /// Lleva demasiado sin empezar lo pedido. Solo lo dice una vez.
    pub fn gave_up(&mut self) -> bool {
        self.asked.take_if(|a| a.2.elapsed() > PATIENCE).is_some()
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn just_hushed(&self) -> bool {
        self.hushed.is_some_and(|t| t.elapsed() < HUSH)
    }

    pub fn position(&self) -> u64 {
        match &self.asked {
            Some((_, at, _)) => *at,
            None if self.running => self.at + self.since.elapsed().as_millis() as u64,
            None => self.at,
        }
    }

    /// Pone `uri` desde `at`.
    pub fn cue(&mut self, uri: &str, at: u64) {
        if !self.active {
            self.send(Do::Activate);
        }
        // El orden lo lleva la cola común.
        if self.own_order {
            self.own_order = false;
            self.send(Do::Shuffle(false));
            self.send(Do::Repeat("off".into()));
        }
        self.send(Do::Play(Some(uri.to_owned())));
        if at > 0 {
            self.send(Do::Seek(at));
        }
        self.asked = Some((uri.to_owned(), at, Instant::now()));
        self.queued = None;
        self.hushed = None;
    }

    pub fn resume(&mut self) {
        if !self.active {
            self.send(Do::Activate);
        }
        self.hushed = None;
        self.send(Do::Play(None));
    }

    pub fn pause(&mut self) {
        self.at = self.position();
        self.since = Instant::now();
        if self.running || self.asked.is_some() {
            self.send(Do::Pause);
        }
        self.asked = None;
        self.running = false;
        self.hushed = Some(Instant::now());
    }

    pub fn seek(&mut self, ms: u64) {
        self.send(Do::Seek(ms));
        match &mut self.asked {
            Some(a) => a.1 = ms,
            None => (self.at, self.since) = (ms, Instant::now()),
        }
    }

    pub fn queue(&mut self, uri: &str) {
        self.send(Do::AddToQueue(uri.to_owned()));
        self.queued = Some(uri.to_owned());
    }

    pub fn hear(&mut self, e: &Event) -> Heard {
        match e {
            Event::Auth { logged_in, is_active } => {
                let lost = self.active && !is_active && self.asked.is_none();
                (self.ready, self.active) = (*logged_in, *is_active);
                if lost {
                    self.running = false;
                    return Heard::Gone;
                }
            }
            Event::Track(Entity { uri, .. }) if !uri.is_empty() && *uri != self.now => {
                let at = self.position();
                self.now.clone_from(uri);
                (self.at, self.since) = (0, Instant::now());
                if self.queued.as_ref() == Some(uri) {
                    self.queued = None;
                }
                // Mientras no llegue lo pedido, lo demás es de antes.
                if self.asked.is_none() {
                    return Heard::Changed { uri: uri.clone(), at };
                }
            }
            Event::Position { position_ms, advancing } => {
                if self.asked.as_ref().is_some_and(|a| a.0 != self.now) {
                    return Heard::Nothing;
                }
                (self.at, self.since, self.running) = (*position_ms, Instant::now(), *advancing);
                return match (self.asked.take_if(|_| *advancing).is_some(), advancing) {
                    (true, _) => Heard::Started,
                    (_, true) => Heard::Playing,
                    // Parado de verdad lo dice `Status`: aquí puede ser solo la red.
                    _ => Heard::Nothing,
                };
            }
            Event::Status(s) if self.asked.is_none() && s != "playing" && s != "buffering" => {
                self.at = self.position();
                self.since = Instant::now();
                self.running = false;
                return Heard::Paused;
            }
            Event::Options { shuffle, repeat } => self.own_order = *shuffle || repeat != "off",
            _ => {}
        }
        Heard::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};

    fn partner() -> (Partner, Receiver<Do>) {
        let (tx, rx) = channel();
        let mut p = Partner::new(tx);
        p.hear(&Event::Auth { logged_in: true, is_active: true });
        (p, rx)
    }
    fn track(uri: &str) -> Event {
        Event::Track(Entity { uri: uri.into(), ..Default::default() })
    }
    fn at(ms: u64, advancing: bool) -> Event {
        Event::Position { position_ms: ms, advancing }
    }

    #[test]
    fn waits_for_what_it_asked() {
        let (mut p, _rx) = partner();
        p.hear(&track("a"));
        p.hear(&at(50_000, true));
        p.cue("b", 0);
        // Lo que llega de la anterior no confunde.
        assert_eq!(p.hear(&at(50_500, true)), Heard::Nothing);
        assert_eq!(p.position(), 0);
        assert_eq!(p.hear(&Event::Status("paused".into())), Heard::Nothing);
        assert_eq!(p.hear(&track("b")), Heard::Nothing);
        assert_eq!(p.hear(&at(0, false)), Heard::Nothing);
        assert_eq!(p.hear(&at(10, true)), Heard::Started);
        assert!(p.has("b") && !p.waiting());
    }

    #[test]
    fn tells_when_it_moves_on_by_itself() {
        let (mut p, _rx) = partner();
        p.cue("a", 0);
        p.hear(&track("a"));
        p.hear(&at(199_000, true));
        p.queue("b");
        let Heard::Changed { uri, at } = p.hear(&track("b")) else { panic!() };
        assert!(uri == "b" && at >= 199_000 && p.queued.is_none());
        assert!(p.position() < 100, "la nueva empieza de cero");
    }

    #[test]
    fn activates_and_puts_order_aside() {
        let (tx, rx) = channel();
        let mut p = Partner::new(tx);
        p.hear(&Event::Options { shuffle: true, repeat: "off".into() });
        p.cue("a", 700);
        let sent: Vec<String> = rx.try_iter().map(|c| format!("{c:?}")).collect();
        assert_eq!(sent, ["Activate", "Shuffle(false)", "Repeat(\"off\")", "Play(Some(\"a\"))", "Seek(700)"]);
    }

    #[test]
    fn notices_another_device() {
        let (mut p, _rx) = partner();
        assert_eq!(p.hear(&Event::Auth { logged_in: true, is_active: false }), Heard::Gone);
        assert_eq!(p.hear(&Event::Auth { logged_in: true, is_active: true }), Heard::Nothing);
    }
}
