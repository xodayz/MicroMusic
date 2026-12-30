//! Lo que se cuenta al abrir la app por primera vez después de actualizarla.
//!
//! Al subir la versión en `Cargo.toml` hay que añadir aquí su entrada: una prueba lo exige.
//! Solo funciones y cambios que el usuario note al usarla, y dónde están; lo estético no va. Si
//! una versión no trae nada así, se deja la lista vacía y no sale ninguna ventana.

use crate::config::Config;
use crate::release::{current, parse_version};
use crate::views::ic;

pub struct New {
    /// El mismo icono que hay que buscar en la app.
    pub icon: char,
    pub title: &'static str,
    pub what: &'static str,
    /// Cómo se llega.
    pub how: &'static str,
}

/// De la más nueva a la más antigua.
const NEWS: &[(&str, &[New])] = &[("0.7.1", &[]), (
    "0.7.0",
    &[
        New {
            icon: ic::SETTINGS,
            title: "YouTube Music",
            what: "Escucha con tu cuenta de YouTube Music. Necesita Premium.",
            how: "Ajustes, en General: «Conectar» y entra con Google.",
        },
        New {
            icon: ic::LINK,
            title: "Spotify y YouTube Music, juntos",
            what: "Tus playlists, las búsquedas y la cola de los dos en un solo sitio. El icono dice de dónde es cada cosa.",
            how: "Ajustes, en General: conecta los dos y activa «Fusionar servicios».",
        },
        New {
            icon: ic::PEOPLE,
            title: "Jam",
            what: "Escucha lo mismo a la vez que tus amigos, cada uno desde su cuenta. Todos añaden canciones.",
            how: "Pulsa este icono en la barra de abajo y comparte el enlace.",
        },
        New {
            icon: ic::SETTINGS,
            title: "Crossfade",
            what: "El final de cada canción se mezcla con el principio de la siguiente, también entre los dos servicios.",
            how: "Ajustes, en Reproductor: elige los segundos.",
        },
    ],
), ("0.6.1", &[]), (
    "0.6.0",
    &[
        New {
            icon: ic::PERSON,
            title: "Perfil",
            what: "Tus playlists, los artistas que sigues y lo que más escuchas.",
            how: "Pulsa tu nombre, abajo en la barra lateral.",
        },
        New {
            icon: ic::STATS,
            title: "Estadísticas",
            what: "Minutos, racha de días y horas favoritas. Están apagadas hasta que las actives.",
            how: "En tu perfil, pulsa «Estadísticas».",
        },
        New {
            icon: ic::FOLDER,
            title: "Carpetas de playlists",
            what: "Agrupa tus playlists. Solo se ven en MicroMusic.",
            how: "Clic derecho en una playlist, o el «+» de tu biblioteca.",
        },
        New {
            icon: ic::SEARCH,
            title: "Resultado principal",
            what: "Lo que mejor encaja con tu búsqueda sale arriba, en grande.",
            how: "Pulsa este icono y busca cualquier cosa.",
        },
        New {
            icon: ic::SPEAKER,
            title: "Modo de audio exclusivo",
            what: "La música va directa a tu salida de audio, sin mezclarse con otros programas.",
            how: "Ajustes, en el apartado Reproductor.",
        },
    ],
), (
    "0.5.0",
    &[
        New {
            icon: ic::EQUALIZER,
            title: "Ecualizador",
            what: "Ajusta graves y agudos, y guarda hasta 5 presets.",
            how: "Pulsa este icono en la barra de abajo, junto a la cola.",
        },
        New {
            icon: ic::MENU,
            title: "Barra lateral encogible",
            what: "Déjala solo con iconos para tener más espacio.",
            how: "Pulsa este icono, arriba en la barra lateral.",
        },
        New {
            icon: ic::SETTINGS,
            title: "Ajustes por apartados",
            what: "Las opciones ahora están agrupadas por temas.",
            how: "Pulsa este icono, abajo junto a tu nombre.",
        },
    ],
)];

/// La última versión publicada sin esta ventana: es la que tenía quien no lleva nada apuntado.
const BEFORE: &str = "0.4.1";
/// Quien se salte muchas versiones ve solo lo más nuevo.
const MOST: usize = 5;

/// Lo que hay que contar al arrancar. Quien acaba de instalar la app no viene de otra versión.
pub fn pending(config: &mut Config) -> Vec<&'static New> {
    let now = current();
    if !config.setup_done {
        seen(config);
        return Vec::new();
    }
    let list = between(NEWS, &config.seen_version, &now);
    if list.is_empty() {
        seen(config);
    }
    list
}

/// Apunta que ya se contó lo de esta versión.
pub fn seen(config: &mut Config) {
    let now = current();
    if config.seen_version != now {
        config.seen_version = now;
        config.save();
    }
}

/// Lo de la última versión que trajo algo, para volver a verlo desde Ajustes.
pub fn latest() -> Vec<&'static New> {
    NEWS.iter().map(|(_, l)| l.iter().collect::<Vec<_>>()).find(|l| !l.is_empty()).unwrap_or_default()
}

fn between<'a>(news: &[(&str, &'a [New])], from: &str, to: &str) -> Vec<&'a New> {
    let from = parse_version(from).or(parse_version(BEFORE));
    let to = parse_version(to);
    news.iter().filter(|(v, _)| parse_version(v) > from && parse_version(v) <= to).flat_map(|(_, l)| l.iter()).take(MOST).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn new(title: &'static str) -> New {
        New { icon: ' ', title, what: "", how: "" }
    }
    const SOME: &[(&str, &[New])] = &[("0.10.0", &[new("c")]), ("0.6.0", &[]), ("0.5.0", &[new("a"), new("b")]), ("0.4.1", &[new("vieja")])];

    fn titles(from: &str, to: &str) -> Vec<&'static str> {
        between(SOME, from, to).iter().map(|n| n.title).collect()
    }

    #[test]
    fn tells_only_what_is_new() {
        assert_eq!(titles("0.5.0", "0.10.0"), ["c"]);
        assert_eq!(titles("0.4.1", "0.10.0"), ["c", "a", "b"], "lo más nuevo, primero");
        assert_eq!(titles("", "0.5.0"), ["a", "b"], "actualizar desde antes de que existiera");
        assert!(titles("0.5.0", "0.5.0").is_empty(), "solo una vez");
        assert!(titles("0.5.0", "0.6.0").is_empty(), "versión sin nada que contar");
        assert!(titles("0.10.0", "0.5.0").is_empty(), "volver a una versión anterior");
    }

    #[test]
    fn this_version_is_listed() {
        assert_eq!(NEWS[0].0, env!("CARGO_PKG_VERSION"), "falta contar las novedades de esta versión");
        assert!(NEWS.windows(2).all(|w| parse_version(w[0].0) > parse_version(w[1].0)));
        assert!(NEWS.iter().flat_map(|(_, l)| l.iter()).all(|n| !n.title.is_empty() && !n.how.is_empty()));
    }
}
