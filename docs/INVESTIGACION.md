# MicroMusic — Investigación de viabilidad

*Fecha: 11 de noviembre de 2026. Ampliada el 22 de diciembre en [COMPARATIVA.md](COMPARATIVA.md) (funciones, caducidades y política).*

## Resumen

**Sí es viable**, con una condición: **hace falta Spotify Premium**. No hay ninguna vía,
oficial ni no oficial, para hacer un reproductor de escritorio propio con una cuenta Free.

La arquitectura recomendada **no reproduce el audio con código propio**: usa
**Spotify Soloist**, el cliente oficial "sin interfaz" que Spotify publicó en agosto de 2026
(es un programa nativo, sin Electron, para Windows x86_64, macOS y Linux).
Nuestra app en Rust es la interfaz (biblioteca, búsqueda, playlists, controles) y le da
órdenes a Soloist por un WebSocket local.

```
┌────────────────────────── MicroMusic (Rust, egui) ──────────────────────────┐
│  Interfaz: biblioteca · búsqueda · playlists · álbumes · cola · controles   │
│        │                                         │                          │
│        │ HTTPS (OAuth PKCE)                      │ WebSocket 127.0.0.1      │
│        ▼                                         ▼                          │
│  Spotify Web API                        soloist.exe (proceso hijo)          │
│  (metadatos, biblioteca,                (descarga, descifra y reproduce     │
│   iniciar reproducción)                  el audio con WASAPI)               │
└─────────────────────────────────────────────────────────────────────────────┘
```

## Las tres piezas que existen

### 1. librespot (Rust, código abierto, no oficial)

- Biblioteca que implementa el protocolo interno de Spotify; la usan ncspot, spotify-player, Spot, etc.
- **Problema grave (2025-2026):** Spotify cambió cómo entrega las claves de audio.
  Las cuentas creadas después de una fecha de corte ya no pueden obtenerlas y la
  reproducción falla con `audio key error 0 1`. Afecta a **todas** las versiones y
  **no hay solución conocida** (aviso en el README de librespot, issue #1649).
- Usarla probablemente infringe los términos de Spotify (lo dicen sus propios autores).
- Conclusión: depender solo de librespot es arriesgado. Se puede añadir como motor
  alternativo para cuentas antiguas, pero no como base.

### 2. Spotify Web API (oficial)

Sirve para todo lo que *no* es audio: biblioteca, playlists, búsqueda, álbumes, artistas,
y para **controlar** cualquier dispositivo Spotify Connect (play/pausa/siguiente/volumen…).

Restricciones desde febrero/marzo de 2026 (modo desarrollo):

| Restricción | Efecto en MicroMusic |
|---|---|
| El dueño de la app necesita **Premium** | Necesitas Premium (ya lo exige el audio). |
| Máximo **5 usuarios** por app | Uso personal: sin problema. No se puede distribuir a mucha gente. |
| Búsqueda limitada a **10 resultados** por página | Se pagina; poco impacto. |
| El contenido de playlists **solo** se puede leer si eres dueño o colaborador | Las playlists de otros (p. ej. las de Spotify) no muestran canciones, **pero sí se pueden reproducir enteras**, y Soloist muestra la cola con las siguientes. |
| Eliminados: novedades, categorías, top tracks de artista, batch | Sin pantalla "Explorar". El artista muestra su discografía. |
| Guardar/quitar "Me gusta" → `PUT/DELETE /me/library` | Ya usado en el código. |

### 3. Spotify Soloist (oficial, agosto 2026)

- Cliente oficial **sin interfaz** que aparece como dispositivo Spotify Connect y reproduce
  el audio localmente. Windows usa WASAPI.
- Expone un **WebSocket local** con eventos (canción, posición, cola, volumen…) y comandos
  (`play` con URI de canción/álbum/playlist, pausa, seek, volumen, shuffle, repeat, cola).
- Requisitos y limitaciones:
  - Una **API key** de Soloist generada en el dashboard de desarrolladores (cuenta Premium).
  - **Emparejar una vez**: la primera vez hay que elegir el dispositivo desde la app de
    Spotify del móvil (misma red Wi-Fi). Luego la sesión queda guardada.
  - **Cada build caduca a los 90 días**: hay que descargar una versión nueva cada ~3 meses
    (si caduca, sale con código 10 y MicroMusic lo avisa).
  - **No se puede redistribuir**: cada usuario se lo descarga de Spotify.

## Consumo de memoria esperado

Medido el 11/11/2026 en este PC (Windows 11, GPU NVIDIA + Intel):

| Componente | Memoria privada | Working set |
|---|---|---|
| Cliente oficial de Spotify (8 procesos) | **726 MB** | 274 MB |
| MicroMusic con renderer OpenGL (glow), elegido | **~146 MB** | ~115 MB |
| MicroMusic con renderer wgpu (DirectX 12), descartado | ~383 MB | ~369 MB |
| soloist.exe esperando emparejamiento | ~7 MB | ~23 MB |
| soloist.exe **reproduciendo** | **~42 MB** | ~64 MB |
| **Total reproduciendo (MicroMusic + Soloist)** | **~190–245 MB** | ~150 MB |

Es decir, entre **3 y 4 veces menos** memoria que el cliente oficial.

**Nota sobre el emparejamiento:** en este PC Soloist no se anunciaba por mDNS y el
móvil no lo veía. MicroMusic lo resuelve anunciando él mismo el servicio `_spotify-connect._tcp` (con
`CPath=/zc`) apuntando al puerto de Soloist (`src/mdns.rs`); tras emparejar una vez, la sesión queda guardada.

La mayor parte de lo que consume MicroMusic son las DLL de los drivers gráficos
(NVIDIA/Intel) que Windows carga en cualquier app con aceleración gráfica; el código
propio de la app ocupa muy poco. El ejecutable pesa 5,7 MB.

## Elecciones técnicas

| Necesidad | Elección | Motivo |
|---|---|---|
| Interfaz | **egui / eframe** (renderer `glow`) | Muy ligera, un solo `.exe`, fácil de aprender para quien empieza en Rust. |
| HTTP | **ureq** (bloqueante) | Sin `async`/tokio: más simple de entender. Cada petición va en su propio hilo. |
| Login | OAuth 2.0 **Authorization Code + PKCE** | No hace falta "client secret"; redirección a `http://127.0.0.1:8898/callback`. |
| Control de Soloist | **tungstenite** (WebSocket síncrono) | Simple; un hilo dedicado. |
| Carátulas | `egui_extras` con cargador HTTP | Las imágenes se descargan y cachean solas. |

## Riesgos

1. **Spotify cambia las reglas** (ya lo hizo en 2024, 2025 y 2026). Soloist es oficial,
   lo cual reduce el riesgo frente a librespot, pero es un producto nuevo.
2. **Caducidad de Soloist cada 90 días** — molestia de mantenimiento, no bloqueo.
3. **Playlists ajenas sin listado de canciones** — limitación de la Web API.
4. Sin Soloist configurado, MicroMusic funciona igualmente como **mando a distancia**
   de otro dispositivo (móvil, altavoz…), pero no reproduce en el PC.

## Veredicto

Construible y útil para uso personal. Lo básico de un "Spotify" (iniciar sesión, biblioteca,
playlists, canciones favoritas, búsqueda, álbumes, artistas, reproducir, pausa, saltar,
seek, volumen, aleatorio, repetir, cola, "me gusta") cabe dentro de lo que permiten la Web
API y Soloist. Lo que **no** se puede replicar: Explorar/categorías, top tracks de artista,
letras, Spotify Free.

## Fuentes

- [librespot — README (aviso de compatibilidad de cuentas)](https://github.com/librespot-org/librespot)
- [librespot issue #1649 — Audio key error](https://github.com/librespot-org/librespot/issues/1649)
- [Spotify — February 2026 Web API Dev Mode Changes, Migration Guide](https://developer.spotify.com/documentation/web-api/tutorials/february-2026-migration-guide)
- [Spotify — Update on Developer Access and Platform Security (6 feb 2026)](https://developer.spotify.com/blog/2026-02-06-update-on-developer-access-and-platform-security)
- [TechCrunch — Spotify changes developer mode API to require premium accounts](https://techcrunch.com/2026/02/06/spotify-changes-developer-mode-api-to-require-premium-accounts-limits-test-users/)
- [Introducing Spotify Soloist (13 ago 2026)](https://developer.spotify.com/blog/2026-08-13-introducing-spotify-soloist)
- [Spotify Soloist — Overview](https://developer.spotify.com/documentation/soloist/concepts/overview)
- [Spotify Soloist — Getting started](https://developer.spotify.com/documentation/soloist/tutorials/getting-started)
- [Spotify Soloist — WebSocket API](https://developer.spotify.com/documentation/soloist/reference/websocket-api)
- [Web API — Save Items to Library](https://developer.spotify.com/documentation/web-api/reference/save-library-items)
