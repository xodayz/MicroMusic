//! Los enlaces `micromusic://jam/CÓDIGO`: Windows abre con ellos la app desde una invitación.
//!
//! Un enlace lo puede escribir cualquiera, así que solo vale esa forma exacta y nunca hace nada
//! por su cuenta: abre la ventana de unirse, y decide quien la ve.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Mutex;
use std::time::Duration;
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};

const SCHEME: &str = "micromusic:";
/// Lo que se dicen dos MicroMusic por el puerto local. Una web no puede empezar así su petición.
const HELLO: &str = "micromusic-jam ";

static INVITE: Mutex<Option<String>> = Mutex::new(None);

fn code(s: &str) -> Option<String> {
    (s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| s.to_ascii_uppercase())
}

fn parse(link: &str) -> Option<String> {
    code(link.strip_prefix(SCHEME)?.strip_prefix("//jam/")?.trim_end_matches('/'))
}

/// ¿Se abrió con un enlace? `Some(None)` si el enlace no vale: se abre como siempre, sin mirar
/// ningún otro argumento que venga dentro.
pub fn from_args(mut args: impl Iterator<Item = String>) -> Option<Option<String>> {
    args.find(|a| a.get(..SCHEME.len()).is_some_and(|p| p.eq_ignore_ascii_case(SCHEME))).map(|a| parse(&a))
}

pub fn keep(code: Option<String>) {
    if code.is_some() {
        *INVITE.lock().unwrap_or_else(|e| e.into_inner()) = code;
    }
}

/// La invitación que está por atender.
pub fn take() -> Option<String> {
    INVITE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Se la pasa al MicroMusic que ya está abierto.
pub fn hand_over(mut to: TcpStream, code: Option<&str>) {
    if let Some(c) = code {
        let _ = to.write_all(format!("{HELLO}{c}").as_bytes());
    }
}

/// Lo que manda otro MicroMusic al abrirse.
pub fn receive(from: TcpStream) -> Option<String> {
    from.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    let mut said = String::new();
    from.take(64).read_to_string(&mut said).ok()?;
    code(said.strip_prefix(HELLO)?)
}

/// Apunta en Windows que estos enlaces son de este programa. Se repite al abrir, por si cambió de
/// carpeta; al desinstalar lo borra el instalador.
pub fn register() {
    let Ok(exe) = std::env::current_exe() else { return };
    let set = |key: &str, name: &str, value: &str| {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (key, name, value) = (wide(&format!("Software\\Classes\\micromusic{key}")), wide(name), wide(value));
        // SAFETY: las tres cadenas acaban en 0 y viven hasta después de la llamada.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0, Some(value.as_ptr().cast()), (value.len() * 2) as u32) };
    };
    set("", "", "URL:MicroMusic");
    set("", "URL Protocol", "");
    set("\\shell\\open\\command", "", &format!("\"{}\" \"%1\"", exe.display()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn only_the_exact_link_counts() {
        assert_eq!(parse("micromusic://jam/abc234").as_deref(), Some("ABC234"));
        assert_eq!(parse("micromusic://jam/ABC234/").as_deref(), Some("ABC234"));
        for bad in ["micromusic://jam/ABC23", "micromusic://jam/ABC2345", "micromusic://jam/ABC23ñ", "micromusic://otro/ABC234", "micromusic:ABC234", "https://jam/ABC234", "micromusic://jam/ABC 34"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        let args = |l: &[&str]| from_args(l.iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter());
        assert_eq!(args(&["app.exe"]), None);
        assert_eq!(args(&["app.exe", "MicroMusic://x", "--instalar-reproductor"]), Some(None));
        assert_eq!(args(&["app.exe", "micromusic://jam/abc234"]), Some(Some("ABC234".into())));
    }

    #[test]
    fn hands_it_to_the_open_one() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let to = || TcpStream::connect(l.local_addr().unwrap()).unwrap();
        hand_over(to(), Some("ABC234"));
        assert_eq!(receive(l.accept().unwrap().0).as_deref(), Some("ABC234"));
        hand_over(to(), None);
        assert_eq!(receive(l.accept().unwrap().0), None);
        // Una web que prueba el puerto.
        to().write_all(b"POST / HTTP/1.1\r\n\r\nmicromusic-jam ABC234").unwrap();
        assert_eq!(receive(l.accept().unwrap().0), None);
    }
}
