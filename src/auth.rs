//! Inicio de sesión con Spotify usando OAuth 2.0 "Authorization Code + PKCE".
//!
//! Flujo:
//! 1. Generamos un `verifier` aleatorio y su `challenge` (SHA-256 en base64url).
//! 2. Abrimos el navegador en accounts.spotify.com/authorize.
//! 3. Spotify redirige a http://127.0.0.1:8898/callback?code=...; un mini servidor
//!    HTTP local recoge el `code`.
//! 4. Cambiamos el `code` por tokens en accounts.spotify.com/api/token.

use crate::config::{now_secs, Tokens};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use rand::distributions::Alphanumeric;
use rand::Rng;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Pide dejar de esperar al navegador.
static CANCEL: AtomicBool = AtomicBool::new(false);
pub const CANCELLED: &str = "Inicio de sesión cancelado";

pub fn cancel_login() {
    CANCEL.store(true, Ordering::Relaxed);
}

pub const REDIRECT_PORT: u16 = 8898;
pub const REDIRECT_URI: &str = "http://127.0.0.1:8898/callback";

const SCOPES: &str = "user-read-private user-library-read user-library-modify \
playlist-read-private playlist-read-collaborative user-read-playback-state \
user-modify-playback-state user-read-currently-playing user-read-recently-played \
user-follow-read user-follow-modify user-top-read user-read-playback-position \
playlist-modify-public playlist-modify-private ugc-image-upload";

/// Vida del refresh token: 180 días desde que el usuario acepta. Renovar no la alarga.
const REFRESH_LIFETIME_DAYS: u64 = 180;

/// Los errores de sesión caducada empiezan así (la interfaz lo usa para pedir un nuevo login).
pub const EXPIRED: &str = "La sesión de Spotify ha caducado";

/// ¿Conviene volver a pedir permiso? (caduca pronto o faltan permisos nuevos)
pub fn renewal_reason(t: &Tokens) -> Option<String> {
    if SCOPES.split_whitespace().any(|s| !t.scope.split_whitespace().any(|g| g == s)) {
        return Some("MicroMusic tiene funciones nuevas que necesitan tu permiso.".into());
    }
    let days = now_secs().saturating_sub(t.authorized_at) / 86_400;
    let left = REFRESH_LIFETIME_DAYS.saturating_sub(days);
    (left <= 10).then(|| format!("Spotify cerrará tu sesión en {left} días."))
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    expires_in: u64,
}

fn random_string(len: usize) -> String {
    rand::thread_rng()
        .sample_iter(&Alphanumeric)
        .take(len)
        .map(char::from)
        .collect()
}

/// Ejecuta el login completo (bloquea hasta que el usuario acepta en el navegador
/// o pasan 5 minutos). Llamar desde un hilo secundario.
pub fn login(client_id: &str) -> Result<Tokens> {
    CANCEL.store(false, Ordering::Relaxed);
    let verifier = random_string(64);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let state = random_string(16);

    let auth_url = url::Url::parse_with_params(
        "https://accounts.spotify.com/authorize",
        &[
            ("client_id", client_id),
            ("response_type", "code"),
            ("redirect_uri", REDIRECT_URI),
            ("code_challenge_method", "S256"),
            ("code_challenge", challenge.as_str()),
            ("state", state.as_str()),
            ("scope", SCOPES),
        ],
    )?;

    // Abrimos el puerto ANTES de lanzar el navegador.
    let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT))
        .with_context(|| format!("No se pudo abrir el puerto {REDIRECT_PORT}"))?;
    listener.set_nonblocking(true)?;

    open::that(auth_url.as_str()).context("No se pudo abrir el navegador")?;

    let code = wait_for_code(&listener, &state)?;

    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .build();
    let resp: TokenResponse = agent
        .post("https://accounts.spotify.com/api/token")
        .send_form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", REDIRECT_URI),
            ("client_id", client_id),
            ("code_verifier", verifier.as_str()),
        ])
        .map_err(describe_ureq_error)?
        .into_json()?;

    let tokens = Tokens {
        access_token: resp.access_token,
        refresh_token: resp.refresh_token.unwrap_or_default(),
        expires_at: now_secs() + resp.expires_in.saturating_sub(60),
        authorized_at: now_secs(),
        scope: resp.scope.unwrap_or_else(|| SCOPES.to_owned()),
    };
    tokens.save();
    Ok(tokens)
}

/// Renueva el access token usando el refresh token.
pub fn refresh(agent: &ureq::Agent, client_id: &str, old: &Tokens) -> Result<Tokens> {
    let resp: TokenResponse = agent
        .post("https://accounts.spotify.com/api/token")
        .send_form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", old.refresh_token.as_str()),
            ("client_id", client_id),
        ])
        .map_err(|e| {
            let e = describe_ureq_error(e);
            // Solo `invalid_grant` obliga a volver a entrar; un fallo de red no.
            if e.to_string().contains("invalid_grant") { anyhow!("{EXPIRED}") } else { e }
        })?
        .into_json()?;
    let tokens = Tokens {
        access_token: resp.access_token,
        // Spotify puede devolver un refresh token nuevo; si no, se mantiene el anterior.
        refresh_token: resp
            .refresh_token
            .unwrap_or_else(|| old.refresh_token.clone()),
        expires_at: now_secs() + resp.expires_in.saturating_sub(60),
        authorized_at: old.authorized_at,
        scope: resp.scope.unwrap_or_else(|| old.scope.clone()),
    };
    tokens.save();
    Ok(tokens)
}

fn wait_for_code(listener: &TcpListener, expected_state: &str) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        if CANCEL.load(Ordering::Relaxed) {
            bail!(CANCELLED);
        }
        if Instant::now() > deadline {
            bail!("Tiempo de espera agotado para el login (5 min)");
        }
        let (mut stream, _) = match listener.accept() {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;

        let mut request_line = String::new();
        BufReader::new(&stream).read_line(&mut request_line)?;
        // "GET /callback?code=...&state=... HTTP/1.1"
        let path = request_line.split_whitespace().nth(1).unwrap_or("/");
        let url = url::Url::parse(&format!("http://127.0.0.1{path}"))?;
        if url.path() != "/callback" {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            continue;
        }

        let get = |k: &str| {
            url.query_pairs()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.into_owned())
        };

        let (ok, body) = match (get("code"), get("state"), get("error")) {
            (_, _, Some(err)) => (Err(anyhow!("Spotify rechazó el login: {err}")), "Login cancelado."),
            (Some(code), Some(state), None) if state == expected_state => {
                (Ok(code), "Sesión iniciada. Ya puedes cerrar esta pestaña y volver a MicroMusic.")
            }
            _ => (Err(anyhow!("Respuesta de login inválida")), "Respuesta inválida."),
        };

        let html = format!(
            "<!doctype html><meta charset=utf-8><title>MicroMusic</title>\
             <body style=\"font-family:sans-serif;background:#111;color:#eee;\
             display:grid;place-items:center;height:100vh\"><h2>{body}</h2></body>"
        );
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
        );
        return ok;
    }
}

/// Convierte un error de ureq en un mensaje legible (incluye el cuerpo de la respuesta).
pub fn describe_ureq_error(e: ureq::Error) -> anyhow::Error {
    match e {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            anyhow!("HTTP {code}: {}", body.chars().take(300).collect::<String>())
        }
        other => anyhow!("Error de red: {other}"),
    }
}
