//! YouTube Music, solo para cuentas Premium.
//!
//! No tiene API oficial: se habla con la misma que usa su web, con la sesión del usuario.
//! - `login`  : la ventana de Google, en un proceso aparte que se cierra al terminar.
//! - `session`: la sesión guardada (cifrada) y las peticiones.
//! - `player` : de una canción a la dirección de su sonido.
//! - `solver` : resuelve lo que el reproductor de la web calcula para esa dirección.
//! - `source` : descarga el sonido a memoria según hace falta.
//! - `decode` : de AAC a sonido.
//! - `engine` : la cola y lo que suena, con las mismas órdenes que Soloist.
//! - `parse`  : de las pantallas de la web a los modelos de la app.
//! - `catalog`: biblioteca, búsqueda y playlists.

pub mod catalog;
mod decode;
pub mod engine;
pub mod login;
mod parse;
mod player;
pub mod session;
mod solver;
mod source;

#[cfg(feature = "pruebas")]
pub mod probe;
