//! Vúmetro y ecualizador del reproductor de este PC.
//!
//! Soloist manda el sonido directo a Windows. El nivel se lee del mezclador. Para ecualizar,
//! se toma lo que suena de Soloist, se filtra en memoria y se reproduce ya cambiado; mientras,
//! su línea del mezclador se baja a `DUCK` para que no se oiga dos veces. Lo que se toma llega
//! con esa misma bajada, así que se vuelve a subir sin perder calidad (coma flotante).
//!
//! Con YouTube Music el sonido lo hace la propia app: pasa por `Direct` antes de salir y no hay
//! que tomar nada de nadie.
//!
//! Todo ocurre en un hilo propio que duerme si nadie mira el vúmetro ni hay ecualizador.

use crate::wasapi::{self, Capture, Frame, Output, Session, RATE};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

pub const BANDS: [f32; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
/// Subida o bajada máxima de cada banda, en dB.
pub const RANGE: f32 = 12.0;
pub type Gains = [f32; 10];

/// Volumen de la línea de Soloist mientras se ecualiza (-48 dB). Una potencia de dos: volver a
/// subirlo es exacto, y si se encuentra puesto al abrir la app es que se cerró de golpe.
const DUCK: f32 = 1.0 / 256.0;
/// Un cambio de volumen poco a poco, para el crossfade.
#[derive(Clone, Copy)]
struct Ramp {
    from: f32,
    to: f32,
    start: Instant,
    len: Duration,
}

impl Ramp {
    /// Por dónde va y si ya llegó.
    fn at(&self, now: Instant) -> (f32, bool) {
        let x = now.saturating_duration_since(self.start).as_secs_f32() / self.len.as_secs_f32().max(0.001);
        (self.from + (self.to - self.from) * if self.to > self.from { rise(x) } else { 1.0 - fall(x) }, x >= 1.0)
    }
}

/// Las dos curvas del crossfade: la suma de potencias es siempre la misma, así que mientras se
/// cruzan no se nota ni un bache ni una subida.
pub fn rise(x: f32) -> f32 {
    (x.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin()
}

pub fn fall(x: f32) -> f32 {
    (x.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).cos()
}

/// Lo que se guarda en la salida para que no se corte (30 ms), y a partir de cuánto sobra.
const CUSHION: u32 = RATE * 30 / 1000;
const TOO_LATE: u32 = RATE * 120 / 1000;
/// Bajar el volumen tarda un poco en notarse en lo que se toma; mientras, silencio.
const SETTLE: Duration = Duration::from_millis(120);
const RESCAN: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
pub enum Status {
    Off,
    On,
    /// Windows no deja: versión antigua o sonido protegido.
    Failed,
}

#[derive(Default)]
struct Shared {
    /// Proceso de Soloist; 0 si no hay.
    pid: AtomicU32,
    /// Proceso con el que trabaja el hilo ahora mismo.
    attached: AtomicU32,
    stop: AtomicBool,
    eq: Mutex<Option<Gains>>,
    status: AtomicU8,
    levels: [AtomicU32; 2],
    /// El sonido lo hace la app (ver `Direct`): el nivel y el ecualizador son los suyos.
    direct: AtomicBool,
    /// Soloist entra o sale poco a poco.
    ramp: Mutex<Option<Ramp>>,
    /// Última vez que alguien miró el vúmetro.
    watched: Mutex<Option<Instant>>,
}

pub struct Audio {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Audio {
    pub fn new() -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("audio".into()).spawn(move || run(&s)).ok();
        Self { shared, thread }
    }

    /// Para el sonido que hace la propia app.
    pub fn direct(&self) -> Direct {
        self.shared.direct.store(true, Relaxed);
        Direct { shared: self.shared.clone(), eq: Equalizer::new([0.0; 10]), thread: self.thread.as_ref().map(|t| t.thread().clone()) }
    }

    pub fn attach(&self, pid: u32) {
        self.shared.pid.store(pid, Relaxed);
        self.wake();
    }

    /// Suelta a Soloist y espera (un momento) a que su volumen vuelva a ser el de antes.
    pub fn detach(&self) {
        self.attach(0);
        let start = Instant::now();
        while self.shared.attached.load(Relaxed) != 0 && start.elapsed() < Duration::from_millis(400) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// `None` apaga el ecualizador.
    pub fn set_eq(&self, gains: Option<Gains>) {
        *lock(&self.shared.eq) = gains;
        self.wake();
    }

    pub fn status(&self) -> Status {
        match self.shared.status.load(Relaxed) {
            1 => Status::On,
            2 => Status::Failed,
            _ => Status::Off,
        }
    }

    /// Pico de cada canal (0 a 1). Leerlo mantiene despierto el vúmetro.
    pub fn levels(&self) -> Frame {
        let was = lock(&self.shared.watched).replace(Instant::now());
        if was.is_none_or(|t| t.elapsed() > Duration::from_millis(200)) {
            self.wake();
        }
        [0, 1].map(|c| f32::from_bits(self.shared.levels[c].load(Relaxed)))
    }

    fn wake(&self) {
        if let Some(t) = &self.thread {
            t.thread().unpark();
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        self.wake();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ecualizador y vúmetro del sonido que hace la propia app.
pub struct Direct {
    shared: Arc<Shared>,
    eq: Equalizer,
    /// El hilo que lleva la línea de Soloist.
    thread: Option<Thread>,
}

/// La canción que se va durante un crossfade: el mismo ecualizador, con su propia memoria.
pub struct Branch {
    shared: Arc<Shared>,
    eq: Equalizer,
}

impl Branch {
    pub fn process(&mut self, frames: &mut [Frame], level: f32) {
        let gains = *lock(&self.shared.eq);
        self.eq.process(frames, gains.unwrap_or([0.0; 10]), level);
    }
}

impl Direct {
    /// Cambia de canción a otra con distinta frecuencia.
    pub fn set_rate(&mut self, rate: u32) {
        if self.eq.rate != rate as f64 {
            self.eq.rate = rate as f64;
            self.eq.tune();
        }
    }

    /// Ecualiza, pone el volumen y devuelve el pico de cada canal.
    pub fn process(&mut self, frames: &mut [Frame], level: f32) -> Frame {
        let gains = *lock(&self.shared.eq);
        self.shared.status.store(if gains.is_some() { Status::On } else { Status::Off } as u8, Relaxed);
        self.eq.process(frames, gains.unwrap_or([0.0; 10]), level);
        frames.iter().fold([0.0; 2], |p: Frame, f| [p[0].max(f[0].abs()), p[1].max(f[1].abs())])
    }

    /// Separa lo que suena para que se apague por su cuenta mientras entra otra.
    pub fn split(&mut self) -> Branch {
        let mut new = Equalizer::new([0.0; 10]);
        new.rate = self.eq.rate;
        Branch { shared: self.shared.clone(), eq: std::mem::replace(&mut self.eq, new) }
    }

    /// Lleva el volumen de Soloist (0 a 1) de un sitio a otro. Al llegar a 1 vuelve al suyo.
    pub fn move_partner(&self, from: f32, to: f32, wait_ms: u64, len_ms: u64) {
        *lock(&self.shared.ramp) = Some(Ramp { from, to, start: Instant::now() + Duration::from_millis(wait_ms), len: Duration::from_millis(len_ms) });
        if let Some(t) = &self.thread {
            t.unpark();
        }
    }

    /// Con los dos servicios se turnan: `false` mientras suena Soloist.
    pub fn take_over(&self, ours: bool) {
        self.shared.direct.store(ours, Relaxed);
    }

    pub fn show(&self, peaks: Frame) {
        if !self.shared.direct.load(Relaxed) {
            return;
        }
        for (l, p) in self.shared.levels.iter().zip(peaks) {
            l.store(p.to_bits(), Relaxed);
        }
    }
}

impl Drop for Direct {
    fn drop(&mut self) {
        self.show([0.0; 2]);
        self.shared.direct.store(false, Relaxed);
    }
}

// ── El hilo ──

fn run(shared: &Shared) {
    wasapi::init();
    let mut pid = 0;
    let mut sessions: Vec<Session> = Vec::new();
    let mut scanned = Instant::now();
    let mut engine: Option<Engine> = None;
    let mut retry_at = Instant::now();
    let mut faded = Faded::default();
    // Si suena la app y no Soloist, el estado lo cuenta ella.
    let say = |s: Status| {
        if !shared.direct.load(Relaxed) {
            shared.status.store(s as u8, Relaxed);
        }
    };
    while !shared.stop.load(Relaxed) {
        let wanted = shared.pid.load(Relaxed);
        if wanted != pid {
            engine = None;
            faded.restore(&sessions);
            *lock(&shared.ramp) = None;
            sessions.clear();
            pid = wanted;
            retry_at = Instant::now();
            scanned = Instant::now() - RESCAN;
            say(Status::Off);
        }
        shared.attached.store(pid, Relaxed);
        if pid == 0 {
            if !shared.direct.load(Relaxed) {
                shared.levels.iter().for_each(|l| l.store(0, Relaxed));
            }
            std::thread::park_timeout(Duration::from_secs(5));
            continue;
        }
        let gains = *lock(&shared.eq);
        let watched = lock(&shared.watched).is_some_and(|t| t.elapsed() < Duration::from_millis(500));
        let ramp = lock(&shared.ramp).map(|r| (r.at(Instant::now()), r.to));
        let idle = gains.is_none() && !watched && ramp.is_none();

        let lost = sessions.is_empty() || sessions.iter().any(|s| !s.alive());
        // Soloist puede abrir su línea justo al empezar: hay que bajarla antes de que se oiga.
        let pause = if ramp.is_some() { RESCAN / 5 } else { RESCAN };
        if scanned.elapsed() >= pause && (lost || !idle) {
            scanned = Instant::now();
            sessions = Session::of(pid);
            match &mut engine {
                Some(e) if e.device != wasapi::default_device() => engine = None,
                Some(e) => e.duck(&sessions),
                None => {
                    undo_leftover(&sessions);
                    faded.undo_leftover(&sessions);
                }
            }
        }
        if let Some(((level, done), to)) = ramp {
            if engine.is_none() {
                faded.set(&sessions, level);
            }
            if done && to >= 1.0 {
                faded.restore(&sessions);
                lock(&shared.ramp).take_if(|r| r.at(Instant::now()).1 && r.to >= 1.0);
            }
        }

        match gains {
            Some(g) if !sessions.is_empty() && engine.is_none() && !faded.active() && Instant::now() >= retry_at => match Engine::start(pid, &sessions, g) {
                Ok(e) => engine = Some(e),
                Err(_) => {
                    say(Status::Failed);
                    retry_at = Instant::now() + Duration::from_secs(5);
                }
            },
            None => {
                engine = None;
                say(Status::Off);
            }
            _ => {}
        }

        let peaks = sessions.iter().map(Session::peaks).fold([0.0f32; 2], |a, b| [a[0].max(b[0]), a[1].max(b[1])]);
        if !shared.direct.load(Relaxed) {
            for (l, p) in shared.levels.iter().zip(peaks) {
                l.store(p.to_bits(), Relaxed);
            }
        }

        match (&mut engine, gains) {
            (Some(e), Some(g)) => match e.step(g, ramp.map_or(1.0, |r| r.0 .0), peaks[0].max(peaks[1])) {
                Ok(true) => say(Status::On),
                // Suena, pero Windows nos da silencio: mejor dejarlo como estaba.
                Ok(false) => {
                    engine = None;
                    say(Status::Failed);
                    retry_at = Instant::now() + Duration::from_secs(60);
                }
                // La salida desapareció (auriculares desconectados…): se vuelve a montar.
                Err(_) => {
                    engine = None;
                    retry_at = Instant::now() + Duration::from_millis(300);
                }
            },
            _ if idle => std::thread::park_timeout(RESCAN),
            _ if ramp.is_some() => std::thread::sleep(Duration::from_millis(8)),
            _ => std::thread::sleep(Duration::from_millis(if sessions.is_empty() { 100 } else { 15 })),
        }
    }
    drop(engine);
    faded.restore(&sessions);
    shared.attached.store(0, Relaxed);
}

/// La línea de Soloist mientras entra o sale. Windows recuerda el volumen de cada programa: el que
/// tenía se apunta en un archivo por si la app se cierra de golpe a medias.
#[derive(Default)]
struct Faded {
    before: Option<f32>,
    checked: bool,
}

impl Faded {
    fn note() -> std::path::PathBuf {
        crate::config::app_dir().join("volumen-crossfade.txt")
    }

    fn active(&self) -> bool {
        self.before.is_some()
    }

    fn set(&mut self, sessions: &[Session], level: f32) {
        let Some(first) = sessions.first() else { return };
        let before = *self.before.get_or_insert_with(|| {
            let v = first.volume();
            let _ = std::fs::write(Self::note(), v.to_string());
            v
        });
        sessions.iter().for_each(|s| s.set_volume(before * level));
    }

    fn restore(&mut self, sessions: &[Session]) {
        if let Some(v) = self.before.take() {
            sessions.iter().for_each(|s| s.set_volume(v));
            let _ = std::fs::remove_file(Self::note());
        }
    }

    fn undo_leftover(&mut self, sessions: &[Session]) {
        if self.active() || sessions.is_empty() || std::mem::replace(&mut self.checked, true) {
            return;
        }
        if let Some(v) = std::fs::read_to_string(Self::note()).ok().and_then(|t| t.trim().parse::<f32>().ok()) {
            self.before = Some(v.clamp(0.0, 1.0));
            self.restore(sessions);
        }
    }
}

/// Si la app se cerró de golpe con el ecualizador puesto, Windows recuerda el volumen bajado.
fn undo_leftover(sessions: &[Session]) {
    for s in sessions.iter().filter(|s| is_ducked(s)) {
        s.set_volume(1.0);
    }
}

fn is_ducked(s: &Session) -> bool {
    (s.volume() - DUCK).abs() < DUCK * 0.01
}

struct Engine {
    capture: Capture,
    /// `None` solo al desmontarlo.
    output: Option<Output>,
    device: Option<String>,
    ducked: Vec<Session>,
    /// Volumen que tenían antes de bajarlas.
    before: f32,
    quiet_until: Instant,
    /// Desde cuándo suena algo pero solo llega silencio.
    mute_since: Option<Instant>,
    eq: Equalizer,
    buf: Vec<Frame>,
}

impl Engine {
    fn start(pid: u32, sessions: &[Session], gains: Gains) -> windows::core::Result<Self> {
        let output = Output::new()?;
        let capture = Capture::new(pid)?;
        let mut e = Self {
            capture,
            output: Some(output),
            device: wasapi::default_device(),
            ducked: Vec::new(),
            before: sessions.iter().find(|s| !is_ducked(s)).map_or(1.0, Session::volume),
            quiet_until: Instant::now(),
            mute_since: None,
            eq: Equalizer::new(gains),
            buf: Vec::with_capacity(4800),
        };
        e.duck(sessions);
        Ok(e)
    }

    /// Baja las líneas de Soloist (abre una nueva si cambia de salida).
    fn duck(&mut self, sessions: &[Session]) {
        self.ducked = sessions.to_vec();
        self.keep_ducked();
    }

    fn keep_ducked(&mut self) {
        for s in self.ducked.iter().filter(|s| !is_ducked(s)) {
            // Callar antes: a volumen normal, lo que se toma saldría altísimo.
            self.quiet_until = Instant::now() + SETTLE;
            s.set_volume(DUCK);
        }
    }

    /// Pasa a la salida lo que haya llegado. `false` si solo llega silencio aunque suene.
    fn step(&mut self, gains: Gains, level: f32, playing: f32) -> windows::core::Result<bool> {
        self.capture.wait(20);
        self.buf.clear();
        self.capture.read(&mut self.buf)?;
        let peak = self.buf.iter().flatten().fold(0.0f32, |a, x| a.max(x.abs()));

        if peak > 0.0 || playing < 0.01 {
            self.mute_since = None;
        } else if self.mute_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(2) {
            return Ok(false);
        }

        // Alguien subió la línea desde el mezclador: callar hasta que vuelva a su sitio.
        if peak > DUCK * 1.5 {
            self.quiet_until = Instant::now() + SETTLE;
        }
        self.keep_ducked();
        let quiet = Instant::now() < self.quiet_until;
        self.eq.process(&mut self.buf, gains, if quiet { 0.0 } else { level / DUCK });

        let Some(output) = &self.output else { return Ok(true) };
        let pending = output.pending()?;
        if pending == 0 && !self.buf.is_empty() {
            output.write(&[[0.0; 2]; CUSHION as usize])?;
        }
        if pending < TOO_LATE {
            output.write(&self.buf)?;
        }
        Ok(true)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Primero callar lo nuestro y después devolver el volumen: nunca suenan los dos.
        self.output = None;
        for s in &self.ducked {
            s.set_volume(self.before);
        }
    }
}

// ── Los filtros ──

/// Un filtro de campana (RBJ) para los dos canales.
#[derive(Clone, Copy, Default)]
struct Bell {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

/// Anchura de cada banda: una octava, justo la distancia entre ellas.
const Q: f64 = std::f64::consts::SQRT_2;

impl Bell {
    fn tune(&mut self, hz: f32, db: f32, rate: f64) {
        let w = std::f64::consts::TAU * hz as f64 / rate;
        let (alpha, amp) = (w.sin() / (2.0 * Q), 10f64.powf(db as f64 / 40.0));
        let a0 = 1.0 + alpha / amp;
        self.b = [1.0 + alpha * amp, -2.0 * w.cos(), 1.0 - alpha * amp].map(|x| x / a0);
        self.a = [-2.0 * w.cos(), 1.0 - alpha / amp].map(|x| x / a0);
    }

    fn run(&mut self, ch: usize, x: f64) -> f64 {
        let z = &mut self.z[ch];
        let y = self.b[0] * x + z[0];
        z[0] = self.b[1] * x - self.a[0] * y + z[1];
        z[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// Cuánto sube o baja (en dB) una frecuencia.
    fn db_at(&self, hz: f64, rate: f64) -> f64 {
        let (s1, c1) = (std::f64::consts::TAU * hz / rate).sin_cos();
        let (s2, c2) = (2.0 * s1 * c1, c1 * c1 - s1 * s1);
        let size = |k0: f64, k1: f64, k2: f64| (k0 + k1 * c1 + k2 * c2).powi(2) + (k1 * s1 + k2 * s2).powi(2);
        10.0 * (size(self.b[0], self.b[1], self.b[2]) / size(1.0, self.a[0], self.a[1])).log10()
    }
}

struct Equalizer {
    rate: f64,
    gains: Gains,
    bells: [Bell; 10],
    /// Bajada general para que lo que sube no distorsione.
    room: f64,
    level: f64,
}

impl Equalizer {
    fn new(gains: Gains) -> Self {
        let mut e = Self { rate: RATE as f64, gains, bells: Default::default(), room: 1.0, level: 0.0 };
        e.tune();
        e
    }

    fn tune(&mut self) {
        for ((b, hz), db) in self.bells.iter_mut().zip(BANDS).zip(self.gains) {
            b.tune(hz, db, self.rate);
        }
        self.room = 10f64.powf(-self.highest() / 20.0);
    }

    /// Lo máximo que sube cualquier frecuencia, en dB (0 si ninguna).
    fn highest(&self) -> f64 {
        (0..120).map(|i| 20.0 * 1000f64.powf(i as f64 / 119.0)).map(|hz| self.bells.iter().map(|b| b.db_at(hz, self.rate)).sum::<f64>()).fold(0.0, f64::max)
    }

    /// `level` es el volumen final. Los cambios van poco a poco, para que no se oigan saltos.
    fn process(&mut self, frames: &mut [Frame], goal: Gains, level: f32) {
        for part in frames.chunks_mut(240) {
            if self.gains != goal {
                for (g, to) in self.gains.iter_mut().zip(goal) {
                    *g += (to - *g).clamp(-0.4, 0.4);
                }
                self.tune();
            }
            // Callar es inmediato (ver `Engine::step`); volver a sonar, suave.
            if level == 0.0 {
                self.level = 0.0;
            }
            let flat = self.gains == [0.0; 10];
            for f in part {
                self.level += (level as f64 * self.room - self.level) * 0.002;
                for (ch, x) in f.iter_mut().enumerate() {
                    // Plano no cambia nada: se ahorra el cálculo.
                    let y = if flat { *x as f64 } else { self.bells.iter_mut().fold(*x as f64, |y, b| b.run(ch, y)) };
                    *x = (y * self.level).clamp(-1.0, 1.0) as f32;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Volumen de salida (en dB) de un tono puro, con la misma bajada que en la realidad.
    fn play(gains: Gains, hz: f32) -> f32 {
        let mut e = Equalizer::new(gains);
        let mut v: Vec<Frame> = (0..RATE).map(|i| [(i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin() * DUCK; 2]).collect();
        e.process(&mut v, gains, 1.0 / DUCK);
        let end = &v[RATE as usize / 2..];
        10.0 * (end.iter().map(|f| f[0] * f[0]).sum::<f32>() / end.len() as f32 * 2.0).log10()
    }

    #[test]
    fn flat_changes_nothing() {
        for hz in [40.0, 1000.0, 12000.0] {
            assert!(play([0.0; 10], hz).abs() < 0.05, "{hz}");
        }
    }

    #[test]
    fn bands_move_their_own_frequencies() {
        let mut g = [0.0; 10];
        g[1] = -12.0;
        assert!((play(g, 62.0) + 12.0).abs() < 0.3);
        assert!(play(g, 1000.0).abs() < 0.2);
        // Al subir una, el resto baja en la misma medida: nunca se pasa del máximo.
        g[1] = 12.0;
        assert!(play(g, 62.0).abs() < 0.3);
        assert!((play(g, 1000.0) + 12.0).abs() < 0.4);
    }

    #[test]
    fn never_distorts() {
        for g in [[12.0; 10], [12.0, -12.0, 12.0, -12.0, 12.0, -12.0, 12.0, -12.0, 12.0, -12.0]] {
            for hz in [31.0, 90.0, 700.0, 3000.0, 11000.0] {
                assert!(play(g, hz) < 0.1, "{hz} Hz: {} dB", play(g, hz));
            }
        }
    }

    #[test]
    fn silence_is_immediate() {
        let mut e = Equalizer::new([6.0; 10]);
        let mut v = vec![[0.5f32; 2]; 480];
        e.process(&mut v, [6.0; 10], 0.0);
        assert!(v.iter().flatten().all(|x| *x == 0.0));
    }
}
