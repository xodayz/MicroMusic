# Spotify, función a función

*22 de diciembre de 2026 · MicroMusic 0.2.0 comparado con Spotify de escritorio (Premium)*

- **Sí**: está en MicroMusic.
- **Parcial**: está, con el límite que se indica.
- **No**: Spotify no lo permite o no ofrece forma de hacerlo a apps de terceros.

## Reproducción

| Función | Estado | Detalle |
|---|---|---|
| Reproducir, pausar, anterior, siguiente, avanzar | Sí | El audio lo pone Soloist, el reproductor oficial de Spotify |
| Aleatorio, repetir lista, repetir canción | Sí | |
| Volumen y silenciar | Sí | También con la rueda sobre la barra |
| Igualar volumen entre canciones | Sí | Ajustes → Reproductor |
| Paletas de colores (Spotify no tiene) | Sí | Ajustes → Apariencia, 20 a elegir |
| Cola: ver, añadir y saltar a una canción | Sí | |
| Cola: reordenar o quitar canciones | No | Spotify no ofrece esa orden |
| Historial de lo que acaba de sonar | Sí | Al final del panel de cola |
| Pasar la música a otro dispositivo (Connect) | Sí | Icono de dispositivos |
| Temporizador para dormir | Sí | 15, 30, 45, 60 min o al acabar la canción |
| Teclas multimedia y panel de Windows | Sí | |
| Vista ampliada, minirreproductor, pantalla completa | Sí | |
| Elegir calidad de audio | No | La decide Spotify; se muestra en la vista ampliada cuando informa de ella |
| Ecualizador | Sí | 10 bandas y 5 presets, solo para lo que suena en este PC |
| Modo de audio exclusivo | Sí | Ajustes → Reproductor; con Soloist 2.1 o posterior. El ecualizador no actúa |
| Crossfade, velocidad de podcasts | No | Soloist no los tiene |
| Descargas sin conexión | No | Prohibido a terceros |

## Biblioteca y playlists

| Función | Estado | Detalle |
|---|---|---|
| Me gusta, álbumes, artistas y podcasts guardados | Sí | |
| Filtrar la biblioteca y verla en cuadrícula | Sí | Clic en «Tu biblioteca» |
| Crear, editar y eliminar playlists | Sí | Necesita renovar el acceso una vez |
| Añadir canciones (menú o arrastrando) y quitarlas | Sí | Igual |
| Reordenar canciones arrastrando | Sí | Solo en playlists tuyas, sin filtro ni orden |
| Buscar y ordenar dentro de una lista | Sí | |
| Ver las canciones de playlists ajenas | Parcial | Las que Spotify deja ver desde diciembre de 2026; las demás se pueden reproducir enteras |
| Cambiar la portada de una playlist | Sí | JPG, PNG o WebP; se recorta y se comprime sola |
| Carpetas de playlists | Sí | Propias de MicroMusic: Spotify no comparte las suyas |

## Descubrir

| Función | Estado | Detalle |
|---|---|---|
| Búsqueda por canciones, artistas, álbumes, playlists, podcasts y episodios | Sí | |
| Resultado principal de la búsqueda | Sí | |
| Búsquedas recientes | Sí | |
| Perfil: tus playlists, artistas que sigues y lo que más escuchas | Sí | Sin seguidores ni perfiles de otros; se edita en Spotify |
| Minutos, racha y horas favoritas (Spotify no los enseña) | Sí | Apagado por defecto; se guarda solo en el PC |
| Escuchado hace poco | Sí | |
| Lo que más escuchas (mes, 6 meses, año) | Sí | Necesita renovar el acceso una vez |
| Ficha de artista y seguirlo | Sí | |
| Canciones populares del artista | Parcial | Spotify retiró la lista oficial; se usa la búsqueda |
| Explorar, novedades, artistas parecidos, recomendaciones | No | Spotify retiró el acceso en 2026 |
| DJ | Parcial | Propio, sin voz ni IA: bloques de lo que más escuchas y de artistas parecidos según ListenBrainz (se puede apagar en Ajustes) |
| Wrapped, mixes con IA | No | Solo en las apps oficiales |

## Podcasts, social y otros

| Función | Estado | Detalle |
|---|---|---|
| Podcasts, episodios y por dónde ibas | Sí | |
| Copiar enlace, abrir en Spotify | Sí | |
| Letras | No | La política de Spotify prohíbe integrar letras de terceros y no da las suyas |
| Actividad de amigos, Jam, mensajes | No | Sin acceso para terceros |
| Cuentas gratuitas | No | Hace falta Premium |

## Configuración: qué sigue pidiendo y cada cuánto

| Qué | Antes | Ahora |
|---|---|---|
| Client ID y clave de Soloist | Se volvían a pedir tras un fallo de red | Una sola vez |
| Sesión de Spotify | Fallaba sin explicar por qué | Dura 180 días por norma de Spotify; se avisa 10 días antes y se renueva con un clic |
| Reproductor (caduca a los 90 días) | Descargarlo y sustituirlo a mano | Se actualiza solo; se comprueba la firma de Spotify antes de instalarlo |
| Emparejar con el móvil | Una vez | Una vez |

El Client ID no se puede eliminar: Spotify exige que cada app esté registrada, y en modo
personal admite 5 usuarios como máximo.

## Por qué no se parece a Spotify

La [política para desarrolladores](https://developer.spotify.com/policy) (versión en vigor desde
el 7 de enero de 2027) no permite replicar la experiencia ni el aspecto de Spotify, y no hemos
encontrado una excepción para uso personal. Por eso MicroMusic tiene nombre, logo y diseño
propios. Aun así, un reproductor tan completo podría considerarse una réplica: el riesgo es que
Spotify desactive el Client ID.

## Fuentes

- [Caducidad de las sesiones a los 180 días](https://developer.spotify.com/blog/2026-06-18-refresh-token-expiration)
- [Descargas y caducidad de Soloist](https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates)
- [Cambios de la Web API en 2026](https://developer.spotify.com/documentation/web-api/tutorials/february-2026-migration-guide)
- [Términos para desarrolladores](https://developer.spotify.com/terms)
