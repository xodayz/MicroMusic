# Servidor de los Jams

Mantiene a varios MicroMusic en la misma canción y el mismo segundo. Cada persona escucha desde su
propia cuenta: por aquí no pasa sonido ni ningún dato de acceso.

Solo se guarda, mientras la sala está abierta: su código, una marca al azar, el apodo y el servicio (Spotify o YouTube Music) de cada persona, y la cola (título, artista,
duración, enlace y portada de cada canción). Se borra una hora después de que salga el último.

- `src/room.js`: las reglas de una sala. No depende de Cloudflare.
- `src/page.js`: la página que se abre con el enlace de una invitación (`/j/CÓDIGO`).
- `src/index.js`: la conexión (Workers + un Durable Object por sala, con hibernación).

Pruebas: `npm test`. Publicar: `npx wrangler deploy`. Con el publicado: `cargo test internet -- --ignored`.

Si usas tu propia cuenta de Cloudflare, cambia `SERVER` en `src/jam.rs` por la dirección que te dé.
