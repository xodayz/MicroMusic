# MicroMusic

<img src="assets/logo.svg" width="96" alt="Logo de MicroMusic">

Reproductor de Spotify ligero para escritorio, escrito en **Rust** con **egui**.
Sin Electron: un solo `.exe` pequeño.

> Requiere **Spotify Premium** (lo exigen tanto la Web API como el motor de audio).
> Lee [docs/INVESTIGACION.md](docs/INVESTIGACION.md) para entender por qué y qué límites hay.

## Qué hace

Biblioteca, búsqueda, perfil, playlists (crear, editar, ordenar, carpetas), podcasts, cola, dispositivos, ecualizador, temporizador,
teclas multimedia y minirreproductor. La lista completa, con lo que Spotify no permite, está en
[docs/COMPARATIVA.md](docs/COMPARATIVA.md).

## Cómo funciona por dentro

```
MicroMusic (Rust + egui)
 ├── Web API de Spotify  → biblioteca, búsqueda, iniciar reproducción
 └── soloist.exe (hijo)  → descarga y reproduce el audio; se controla por WebSocket local
```

| Archivo | Qué hace |
|---|---|
| `src/main.rs` | Abre la ventana. |
| `src/app.rs` | Estado de la app y lógica (qué pasa al pulsar cada cosa). |
| `src/views.rs` | Dibujo de la interfaz. |
| `src/api.rs` | Peticiones a la Web API de Spotify. |
| `src/auth.rs` | Login OAuth con PKCE. |
| `src/soloist.rs` | Arranca Soloist y habla con él por WebSocket. |
| `src/updater.rs` | Descarga y actualiza Soloist (comprueba la firma de Spotify). |
| `src/covers.rs` | Carátulas: reintentos, caché en disco y miniaturas. |
| `src/media.rs` | Teclas multimedia y panel de Windows. |
| `src/taskbar.rs` | Botones en la vista previa de la barra de tareas. |
| `src/mdns.rs` | Anuncia el reproductor en la Wi-Fi para emparejarlo. |
| `src/config.rs` | Guarda ajustes y tokens en `%APPDATA%\MicroMusic`. |
| `src/skeleton.rs` | Siluetas mientras carga y pantalla de error. |
| `src/dj.rs` | El DJ: mezcla por bloques lo que te gusta con artistas parecidos. |
| `src/emoji.rs` | Emojis en color. |
| `src/frame.rs` | La ventana sin barra de título, con los botones dentro de la app. |
| `src/picture.rs` | Prepara la imagen de una playlist. |
| `src/stats.rs` | Cuánto escuchas, por día y hora. Apagado por defecto y solo en este PC. |
| `src/profile.rs` | Las pantallas de perfil y de estadísticas. |
| `src/remote.rs` | Solo para pruebas: maneja la app desde fuera. No va en el instalador. |
| `src/release.rs` | Avisa de versiones nuevas y las instala. |
| `src/setup.rs` | Guía paso a paso de la primera vez. |
| `instalador/` | Script del instalador de Windows. |
| `src/themes.rs` | Las 20 paletas de colores y el cálculo de contraste. |
| `src/nav.rs` | La barra lateral, normal o solo con iconos. |
| `src/news.rs` | Lo que se cuenta al abrir la app tras actualizarla. Se rellena con cada versión. |
| `src/settings.rs` | La pantalla de ajustes, con el ecualizador y sus presets. |
| `src/vinyl.rs` | El disco que gira y el vúmetro de la vista grande. |
| `src/aurora.rs` | La aurora boreal del fondo, que se mueve con el sonido. |
| `src/audio.rs` | Nivel y ecualizador del sonido de este PC. Todo en memoria: no guarda audio. |
| `src/wasapi.rs` | Las llamadas al sonido de Windows que usa `audio.rs`. |
| `assets/fonts/` | Fuente LT Saeada (licencia libre OFL, incluida en la carpeta). |

## Instalar (sin saber programar)

1. Abre `MicroMusic-Instalador.exe`. Si Windows avisa de «Windows protegió su PC», pulsa **Más información → Ejecutar de todas formas** (sale porque el instalador no está firmado).
2. Al terminar se abre MicroMusic con una guía de 6 pasos que explica todo. Hace falta Spotify Premium.

Para generar el instalador: `powershell -ExecutionPolicy Bypass -File instalador\crear.ps1` (necesita Rust e [Inno Setup 6](https://jrsoftware.org/isinfo.php)). Queda en `target\instalador`.

Para probar con un perfil vacío, abre la app con la variable `MICROMUSIC_DIR` apuntando a otra carpeta.

## Publicar una versión nueva

La app mira la última versión publicada en GitHub al abrirse y cada 12 horas, y ofrece instalarla.

1. Sube el número de `version` en `Cargo.toml` y ejecuta `instalador\crear.ps1`.
2. Crea en GitHub una *release* con la etiqueta `v` + ese número (por ejemplo `v0.4.0`) y adjunta `MicroMusic-Instalador.exe` sin cambiarle el nombre.
3. En las notas, pon una línea que empiece por «Novedades» y debajo los cambios con guiones: son los que salen en el aviso.

## Puesta en marcha manual

### 1. Compilar

Necesitas [Rust](https://rustup.rs) y, en Windows, *Visual Studio Build Tools* con "Desarrollo de escritorio con C++".

```bash
cargo run --release
```

El ejecutable queda en `target/release/micromusic.exe`. Para probar cambios, `cargo run --profile rapido` compila mucho antes.

### 2. Crear tu app de Spotify (una vez)

1. Entra en <https://developer.spotify.com/dashboard> con tu cuenta Premium y pulsa **Create app**.
2. En *Redirect URIs* añade exactamente: `http://127.0.0.1:8898/callback`
3. Marca **Web API** y guarda.
4. Copia el **Client ID** y pégalo en MicroMusic → Ajustes → *Conexión*.

### 3. Que suene en el PC (una vez)

1. En el dashboard, abre **Spotify Soloist API Key**, genera tu clave y pégala en Ajustes → *Conexión*.
2. En Ajustes → *Reproductor*, pulsa **Descargar**.
3. **Emparejar:** abre Spotify en el móvil (misma Wi-Fi) → icono de dispositivos → elige **MicroMusic**.

A partir de ahí no hay que repetir nada, salvo renovar el acceso con un clic cada 6 meses.
El reproductor se actualiza solo antes de caducar.

Los emojis son de [Twemoji](https://github.com/jdecked/twemoji) (© Twitter y colaboradores, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)). Cada dibujo se descarga de jsDelivr la primera vez que aparece y se guarda en el PC.

## Limitaciones conocidas (impuestas por Spotify en 2026)

- Algunas playlists **que no son tuyas** no muestran su lista de canciones, pero se pueden reproducir enteras.
- Las **estadísticas** están apagadas: las normas de Spotify para desarrolladores no permiten llevar estadísticas de uso. Activarlas es decisión de cada persona.
- No hay Explorar / categorías / novedades / top de un artista (Spotify retiró esos endpoints).
- Máximo 5 usuarios por app de desarrollador: pensado para uso personal.
- No funciona con cuentas Free.
