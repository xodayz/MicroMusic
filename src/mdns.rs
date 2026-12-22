//! Anuncio mDNS de Soloist en la red local.
//!
//! Para emparejar Soloist, la app de Spotify (móvil o PC) tiene que *descubrirlo* en la red
//! mediante mDNS / DNS-SD (servicio `_spotify-connect._tcp`). En algunos PC Windows
//! Soloist no llega a anunciarse y el dispositivo no aparece en la lista. Este módulo lo
//! anuncia por su cuenta: publica el servicio apuntando al servidor HTTP de "zeroconf"
//! que abre Soloist (ruta `/zc`), y responde a las preguntas de otros dispositivos.
//!
//! Todo va en un hilo propio con un socket UDP en el puerto 5353 (compartido con Windows).

use anyhow::{anyhow, Result};
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;
const SERVICE: &str = "_spotify-connect._tcp.local";
const HOST: &str = "micromusic.local";

/// Hilo de anuncio en marcha. Al soltarlo (`drop`) se detiene y envía un "adiós".
pub struct Announcer {
    stop: Arc<AtomicBool>,
}

impl Drop for Announcer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Announcer {
    /// Busca el puerto zeroconf del proceso `pid` (distinto de `ws_port`) y lo anuncia
    /// con el nombre `device_name`. Todo ocurre en segundo plano.
    pub fn start(pid: u32, ws_port: u16, device_name: &str) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let name = device_name.to_owned();
        let _ = std::thread::Builder::new().name("mdns".into()).spawn(move || {
            if let Err(e) = run(pid, ws_port, &name, &flag) {
                eprintln!("mDNS: {e}");
            }
        });
        Self { stop }
    }
}

fn run(pid: u32, ws_port: u16, name: &str, stop: &AtomicBool) -> Result<()> {
    // 1. Puerto del servidor zeroconf de Soloist (tarda un momento en abrirse).
    let deadline = Instant::now() + Duration::from_secs(20);
    let zc_port = loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if let Some(p) = find_listen_port(pid, ws_port) {
            break p;
        }
        if Instant::now() > deadline {
            return Err(anyhow!("no se encontró el puerto zeroconf de Soloist"));
        }
        std::thread::sleep(Duration::from_millis(300));
    };

    // 2. Socket UDP 5353 compartido, unido al grupo multicast en la interfaz de la LAN.
    let ip = local_ipv4().unwrap_or(Ipv4Addr::UNSPECIFIED);
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddr::from(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT)).into())?;
    socket.join_multicast_v4(&MDNS_ADDR, &ip)?;
    if !ip.is_unspecified() {
        socket.set_multicast_if_v4(&ip)?;
    }
    socket.set_multicast_ttl_v4(255)?;
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    let socket: UdpSocket = socket.into();
    let dest = SocketAddr::from(SocketAddrV4::new(MDNS_ADDR, MDNS_PORT));

    let mut answer = build_response(name, zc_port, ip, false);
    let mut current_ip = ip;

    // 3. Anuncios al arrancar (1, 2, 4, 8 s…) y luego cada minuto; respuestas a preguntas.
    let started = Instant::now();
    let mut next = Instant::now();
    let mut interval = Duration::from_secs(1);
    let mut last_reply = Instant::now() - Duration::from_secs(10);
    let mut buf = [0u8; 9000];
    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= next {
            // Si la IP del PC cambió (otra red), rehacemos la respuesta.
            if let Some(new_ip) = local_ipv4().filter(|i| *i != current_ip) {
                current_ip = new_ip;
                answer = build_response(name, zc_port, new_ip, false);
            }
            let _ = socket.send_to(&answer, dest);
            next = Instant::now() + interval;
            interval = if started.elapsed() < Duration::from_secs(15) {
                (interval * 2).min(Duration::from_secs(8))
            } else {
                Duration::from_secs(60)
            };
        }
        if let Ok((n, _from)) = socket.recv_from(&mut buf) {
            if is_query_for_us(&buf[..n]) && last_reply.elapsed() > Duration::from_millis(500) {
                let _ = socket.send_to(&answer, dest);
                last_reply = Instant::now();
            }
        }
    }
    // Adiós: TTL 0 para que los demás lo quiten de la lista enseguida.
    let _ = socket.send_to(&build_response(name, zc_port, current_ip, true), dest);
    Ok(())
}

/// IP de la interfaz que se usa para salir a la red (no envía nada).
fn local_ipv4() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("8.8.8.8:80").ok()?;
    match s.local_addr().ok()? {
        SocketAddr::V4(a) if !a.ip().is_loopback() => Some(*a.ip()),
        _ => None,
    }
}

/// Puerto TCP en escucha del proceso `pid` (que no sea el WebSocket ni sea solo local).
fn find_listen_port(pid: u32, ws_port: u16) -> Option<u16> {
    let mut cmd = std::process::Command::new(crate::updater::system32("netstat.exe"));
    cmd.args(["-ano", "-p", "TCP"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().ok()?;
    parse_netstat(&String::from_utf8_lossy(&out.stdout), pid, ws_port)
}

fn parse_netstat(text: &str, pid: u32, ws_port: u16) -> Option<u16> {
    text.lines().find_map(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // TCP  0.0.0.0:56043  0.0.0.0:0  LISTENING  30512  (el estado puede estar traducido)
        if cols.len() != 5 || !cols[0].eq_ignore_ascii_case("TCP") || cols[4].parse::<u32>().ok()? != pid {
            return None;
        }
        if cols[2] != "0.0.0.0:0" {
            return None; // no es un socket en escucha
        }
        let (addr, port) = cols[1].rsplit_once(':')?;
        let port: u16 = port.parse().ok()?;
        (port != ws_port && !addr.starts_with("127.")).then_some(port)
    })
}

/// ¿Es una pregunta mDNS (no una respuesta) que menciona el servicio de Spotify Connect?
fn is_query_for_us(msg: &[u8]) -> bool {
    msg.len() > 12
        && msg[2] & 0x80 == 0
        && msg.windows(16).any(|w| w.eq_ignore_ascii_case(b"_spotify-connect"))
}

// ---------- Construcción del paquete DNS ----------

fn encode_name(name: &str, out: &mut Vec<u8>) {
    for label in name.split('.') {
        let bytes = &label.as_bytes()[..label.len().min(63)];
        out.push(bytes.len() as u8);
        out.extend_from_slice(bytes);
    }
    out.push(0);
}

fn record(out: &mut Vec<u8>, name: &str, rtype: u16, flush: bool, ttl: u32, data: &[u8]) {
    encode_name(name, out);
    out.extend_from_slice(&rtype.to_be_bytes());
    let class: u16 = if flush { 0x8001 } else { 0x0001 };
    out.extend_from_slice(&class.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

/// Respuesta mDNS con PTR + SRV + TXT + A. `goodbye` pone TTL 0.
fn build_response(device_name: &str, port: u16, ip: Ipv4Addr, goodbye: bool) -> Vec<u8> {
    // El nombre de instancia no puede contener puntos (separan etiquetas).
    let instance = format!("{}.{SERVICE}", device_name.replace('.', " "));
    let ttl = |t: u32| if goodbye { 0 } else { t };

    let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, 4, 0, 0, 0, 0];

    let mut ptr = Vec::new();
    encode_name(&instance, &mut ptr);
    record(&mut out, SERVICE, 12, false, ttl(4500), &ptr);

    let mut srv = vec![0, 0, 0, 0];
    srv.extend_from_slice(&port.to_be_bytes());
    encode_name(HOST, &mut srv);
    record(&mut out, &instance, 33, true, ttl(120), &srv);

    let mut txt = Vec::new();
    for entry in ["CPath=/zc", "VERSION=1.0", "Stack=SP"] {
        txt.push(entry.len() as u8);
        txt.extend_from_slice(entry.as_bytes());
    }
    record(&mut out, &instance, 16, true, ttl(4500), &txt);

    record(&mut out, HOST, 1, true, ttl(120), &ip.octets());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn netstat_finds_zeroconf_port() {
        let text = "\
  Proto  Dirección local  Dirección remota  Estado  PID
  TCP    0.0.0.0:135       0.0.0.0:0         LISTENING   1200
  TCP    127.0.0.1:56042   0.0.0.0:0         LISTENING   30512
  TCP    0.0.0.0:56043     0.0.0.0:0         ESCUCHANDO  30512
  TCP    192.168.1.30:56043 192.168.1.34:5000 ESTABLISHED 30512";
        assert_eq!(parse_netstat(text, 30512, 56042), Some(56043));
        assert_eq!(parse_netstat(text, 999, 56042), None);
    }

    #[test]
    fn response_has_four_answers_and_names() {
        let p = build_response("MicroMusic", 56043, Ipv4Addr::new(192, 168, 1, 30), false);
        assert_eq!(&p[..12], &[0, 0, 0x84, 0, 0, 0, 0, 4, 0, 0, 0, 0]);
        let s = String::from_utf8_lossy(&p);
        assert!(s.contains("MicroMusic") && s.contains("_spotify-connect") && s.contains("CPath=/zc"));
        assert!(p.windows(4).any(|w| w == [192, 168, 1, 30]));
    }

    #[test]
    fn detects_queries_only() {
        let mut q = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        encode_name(SERVICE, &mut q);
        q.extend_from_slice(&[0, 12, 0, 1]);
        assert!(is_query_for_us(&q));
        let r = build_response("X", 1, Ipv4Addr::LOCALHOST, false);
        assert!(!is_query_for_us(&r));
    }
}
