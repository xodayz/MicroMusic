//! Una canción que se descarga a memoria por trozos, primero los que hacen falta ya.

use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use symphonia::core::io::MediaSource;

const BLOCK: u64 = 256 << 10;
const TRIES: u32 = 4;
/// Lo que se lee de una vez, con margen: hasta ahí tiene que haber llegado para no esperar.
const AHEAD: u64 = 64 << 10;

struct State {
    blocks: Vec<Option<Box<[u8]>>>,
    /// Trozo que está esperando quien reproduce.
    want: usize,
    failed: Option<String>,
    closed: bool,
}

struct Shared {
    url: String,
    size: u64,
    agent: ureq::Agent,
    state: Mutex<State>,
    news: Condvar,
    /// Por dónde va quien lee.
    at: AtomicU64,
    jumps: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fetch(&self, block: usize) -> Result<Box<[u8]>, String> {
        let from = block as u64 * BLOCK;
        let to = (from + BLOCK).min(self.size) - 1;
        let r = self.agent.get(&self.url).set("Range", &format!("bytes={from}-{to}")).call().map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("error {code}"),
            ureq::Error::Transport(t) => t.kind().to_string(),
        })?;
        let mut data = Vec::with_capacity(BLOCK as usize);
        r.into_reader().take(BLOCK).read_to_end(&mut data).map_err(|e| e.to_string())?;
        if data.len() as u64 != to - from + 1 {
            return Err("llegó incompleta".into());
        }
        Ok(data.into())
    }

    fn download(&self) {
        let mut tries = 0;
        loop {
            let next = {
                let s = self.lock();
                let missing = |r: std::ops::Range<usize>| r.into_iter().find(|&i| s.blocks[i].is_none());
                match missing(s.want..s.blocks.len()).or_else(|| missing(0..s.want)) {
                    Some(b) if !s.closed => b,
                    _ => return,
                }
            };
            let got = self.fetch(next);
            let mut s = self.lock();
            match got {
                Ok(data) => {
                    s.blocks[next] = Some(data);
                    tries = 0;
                }
                Err(_) if tries + 1 < TRIES => {
                    tries += 1;
                    drop(s);
                    std::thread::sleep(Duration::from_millis(400 << tries));
                    continue;
                }
                Err(e) => {
                    s.failed = Some(e);
                    self.news.notify_all();
                    return;
                }
            }
            self.news.notify_all();
        }
    }
}

pub struct Remote {
    shared: Arc<Shared>,
    at: u64,
}

/// Para mirar cómo va la descarga desde fuera.
#[derive(Clone)]
pub struct Watch(Arc<Shared>);

impl Watch {
    /// ¿Se puede seguir leyendo sin esperar a la red?
    pub fn ready(&self) -> bool {
        let at = self.0.at.load(Relaxed);
        let s = self.0.lock();
        let last = s.blocks.len().saturating_sub(1);
        let block = |p: u64| ((p / BLOCK) as usize).min(last);
        s.failed.is_some() || s.blocks[block(at)..=block(at + AHEAD)].iter().all(Option::is_some)
    }

    /// Al abrirla se finge que no se puede saltar: si no, se recorrería entera antes de sonar.
    pub fn allow_jumps(&self) {
        self.0.jumps.store(true, Relaxed);
    }
}

impl Remote {
    pub fn open(url: String, size: u64, agent: ureq::Agent) -> Self {
        let blocks = (0..size.div_ceil(BLOCK)).map(|_| None).collect();
        let state = Mutex::new(State { blocks, want: 0, failed: None, closed: false });
        let shared = Arc::new(Shared { url, size, agent, state, news: Condvar::new(), at: AtomicU64::new(0), jumps: AtomicBool::new(false) });
        let s = shared.clone();
        let _ = std::thread::Builder::new().name("descarga".into()).spawn(move || s.download());
        Self { shared, at: 0 }
    }

    pub fn watch(&self) -> Watch {
        Watch(self.shared.clone())
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
    }
}

impl Read for Remote {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.shared.size || out.is_empty() {
            return Ok(0);
        }
        let (block, skip) = ((self.at / BLOCK) as usize, (self.at % BLOCK) as usize);
        let mut s = self.shared.lock();
        s.want = block;
        loop {
            if let Some(data) = &s.blocks[block] {
                let n = out.len().min(data.len() - skip);
                out[..n].copy_from_slice(&data[skip..skip + n]);
                self.at += n as u64;
                self.shared.at.store(self.at, Relaxed);
                return Ok(n);
            }
            if let Some(e) = &s.failed {
                return Err(io::Error::other(e.clone()));
            }
            s = self.shared.news.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Seek for Remote {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(d) => self.at.checked_add_signed(d),
            SeekFrom::End(d) => self.shared.size.checked_add_signed(d),
        };
        self.at = at.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        self.shared.at.store(self.at, Relaxed);
        Ok(self.at)
    }
}

impl MediaSource for Remote {
    fn is_seekable(&self) -> bool {
        self.shared.jumps.load(Relaxed)
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.shared.size)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    /// Servidor que entiende `Range` y falla la primera petición.
    pub fn serve(data: Vec<u8>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for (i, c) in l.incoming().flatten().enumerate() {
                let mut range = String::new();
                for line in BufReader::new(&c).lines().map_while(Result::ok).take_while(|l| !l.is_empty()) {
                    if let Some(r) = line.to_lowercase().strip_prefix("range: bytes=") {
                        range = r.to_owned();
                    }
                }
                if i == 0 {
                    let _ = (&c).write_all(b"HTTP/1.1 503 x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                let (a, b) = range.split_once('-').unwrap();
                let part = &data[a.parse().unwrap()..=b.parse().unwrap()];
                let _ = (&c).write_all(format!("HTTP/1.1 206 x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", part.len()).as_bytes());
                let _ = (&c).write_all(part);
            }
        });
        url
    }

    #[test]
    fn reads_and_jumps() {
        let data: Vec<u8> = (0..BLOCK as usize * 3 + 77).map(|i| (i % 251) as u8).collect();
        let mut r = Remote::open(serve(data.clone()), data.len() as u64, ureq::Agent::new());
        r.seek(SeekFrom::Start(BLOCK * 2 + 5)).unwrap();
        let mut four = [0; 4];
        r.read_exact(&mut four).unwrap();
        assert_eq!(four, data[BLOCK as usize * 2 + 5..][..4]);
        r.seek(SeekFrom::Start(0)).unwrap();
        let mut all = Vec::new();
        r.read_to_end(&mut all).unwrap();
        assert!(all == data);
    }

    #[test]
    fn gives_up_when_refused() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        drop(l);
        assert!(Remote::open(url, 10, ureq::Agent::new()).read(&mut [0; 4]).is_err());
    }
}
