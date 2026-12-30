// Las reglas de una sala: quién puede hacer qué y por dónde va la música.
//
// El reloj del servidor manda. `start` es el momento en que la canción actual estaba (o estará) en
// el segundo 0; en pausa, `ms` dice dónde se quedó.

export const MAX_SONGS = 200;
export const MAX_ADD = 100;
export const MAX_MEMBERS = 12;
/** Tiempo para que todos carguen una canción nueva antes de que empiece. */
export const LEAD = 2000;
/** Canciones ya escuchadas que se conservan. */
const KEEP = 10;
/** Los relojes y las versiones de una canción no coinciden al milisegundo. */
const SLACK = 4000;

export class Refused extends Error {}

export function create(key) {
  return { key, queue: [], at: 0, playing: false, start: 0, ms: 0, next: 1, people: [] };
}

/** Quien vuelve con la misma sesión es la misma persona, aunque se cayera todo el mundo. */
export function identify(room, session, fresh) {
  const known = session && room.people.find((p) => p.session === session);
  if (known) return known.id;
  if (session) room.people = [...room.people, { session, id: fresh }].slice(-100);
  return fresh;
}

const text = (v, max) => (typeof v === "string" ? v.replace(/\p{C}/gu, "").trim().slice(0, max) : "");
const time = (v, max) => (Number.isFinite(v) ? Math.min(Math.max(Math.round(v), 0), max) : 0);

export function nickname(v) {
  return text(v, 24) || "Alguien";
}

/** Dónde escucha cada persona: uno de los dos servicios, o ambos. */
export function services(v) {
  return ["spotify", "youtube"].filter((s) => Array.isArray(v) && v.includes(s));
}

const COVERS = /^https:\/\/([a-z0-9-]+\.)*(scdn\.co|spotifycdn\.com|googleusercontent\.com|ggpht\.com|ytimg\.com)\//;

/** Una canción tal como llega, o `null` si no lo es. */
export function song(v) {
  if (typeof v !== "object" || v === null) return null;
  const uri = text(v.uri, 80);
  const URI = /^(spotify|youtube):track:[\w-]{5,40}$/;
  const s = { uri, title: text(v.title, 200), artists: text(v.artists, 200), ms: time(v.ms, 12 * 3600_000) };
  if (!URI.test(uri) || !s.title || s.ms < 1000) return null;
  // La misma en el otro servicio, si quien la añade la conoce.
  const twin = text(v.twin, 80);
  if (URI.test(twin)) s.twin = twin;
  const cover = text(v.cover, 400);
  if (COVERS.test(cover)) s.cover = cover;
  return s;
}

export function current(room) {
  return room.queue[room.at] ?? null;
}

export function position(room, now) {
  return room.playing ? now - room.start : room.ms;
}

function go(room, at, start) {
  room.at = Math.min(Math.max(at, 0), room.queue.length);
  room.ms = 0;
  room.start = start;
  room.playing = room.at < room.queue.length;
  const old = room.at - KEEP;
  if (old > 0) {
    room.queue.splice(0, old);
    room.at -= old;
  }
}

/**
 * Cumple lo que pide `who` ({ id, name, host }). Devuelve qué cambió: "queue" (la cola, y puede que
 * lo que suena), "state" (solo lo que suena) o `null`.
 */
export function handle(room, who, msg, now) {
  const host = () => {
    if (!who.host) throw new Refused("Solo quien creó el Jam puede hacer eso.");
  };
  switch (msg.t) {
    case "add": {
      const songs = (Array.isArray(msg.songs) ? msg.songs : []).slice(0, MAX_ADD).map(song).filter(Boolean);
      if (!songs.length) throw new Refused("No se pudo añadir.");
      const room_left = MAX_SONGS - room.queue.length;
      if (room_left <= 0) throw new Refused("La cola del Jam está llena.");
      const added = songs.slice(0, room_left).map((s) => ({ ...s, id: room.next++, by: who.name, owner: who.id }));
      const over = !current(room);
      if (msg.now) {
        host();
        const to = over ? room.queue.length : room.at + 1;
        room.queue.splice(to, 0, ...added);
        go(room, to, now + LEAD);
      } else {
        const to = room.queue.length;
        room.queue.push(...added);
        // Se había acabado la música: sigue con lo que acaba de llegar.
        if (over) go(room, to, now + LEAD);
      }
      return "queue";
    }
    case "remove": {
      const i = room.queue.findIndex((s) => s.id === msg.id);
      if (i < 0 || i === room.at) return null;
      if (room.queue[i].owner !== who.id) host();
      room.queue.splice(i, 1);
      if (i < room.at) room.at--;
      return "queue";
    }
    case "play":
      host();
      if (room.playing || !current(room)) return null;
      room.start = now + 400 - room.ms;
      room.playing = true;
      return "state";
    case "pause":
      host();
      if (!room.playing) return null;
      room.ms = time(position(room, now), current(room)?.ms ?? 0);
      room.playing = false;
      return "state";
    case "seek": {
      host();
      const s = current(room);
      if (!s) return null;
      room.ms = time(msg.ms, s.ms - 1000);
      room.start = now + 400 - room.ms;
      return "state";
    }
    case "next":
      host();
      if (!current(room)) return null;
      go(room, room.at + 1, now + LEAD);
      return "queue";
    case "prev":
      host();
      if (!room.queue.length) return null;
      go(room, room.at - 1, now + LEAD);
      return "queue";
    case "jump": {
      host();
      const i = room.queue.findIndex((s) => s.id === msg.id);
      if (i < 0) return null;
      go(room, i, now + LEAD);
      return "queue";
    }
    // Se acabó la canción. Lo avisan varios a la vez: solo cuenta el primero, y si es verdad.
    case "ended": {
      const s = current(room);
      if (!s || s.id !== msg.id || !room.playing || position(room, now) < s.ms - SLACK) return null;
      // Empalma con la anterior, para que quien ya pasó solo a la siguiente no tenga que corregir.
      const start = room.start + s.ms;
      go(room, room.at + 1, now - start > SLACK ? now + LEAD : start);
      return "queue";
    }
    default:
      return null;
  }
}

/** Lo que se manda a cada uno. La clave de quien creó la sala no sale nunca de aquí. */
export function view(room, members, now) {
  const { at, playing } = room;
  const people = members.map(({ id, name, host, on = [] }) => ({ id, name, host, on }));
  return { t: "state", now, at, song: current(room)?.id ?? 0, playing, ms: Math.round(position(room, now)), members: people };
}

export function list(room) {
  return { t: "queue", at: room.at, songs: room.queue };
}
