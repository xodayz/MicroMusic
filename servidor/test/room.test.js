import assert from "node:assert/strict";
import test from "node:test";
import { create, current, handle, LEAD, list, MAX_SONGS, nickname, position, Refused, song, view } from "../src/room.js";

const host = { id: "a", name: "Ana", host: true };
const guest = { id: "b", name: "Beto", host: false };
const s = (n, ms = 200_000) => ({ uri: `spotify:track:cancion${n}`, title: `Canción ${n}`, artists: "Lía", ms });

function playing() {
  const r = create("k");
  handle(r, guest, { t: "add", songs: [s(1), s(2), s(3)] }, 1000);
  return r;
}

test("lo primero que se añade empieza a sonar para todos a la vez", () => {
  const r = playing();
  assert.equal(current(r).title, "Canción 1");
  assert.equal(r.playing, true);
  assert.equal(position(r, 1000), -LEAD);
  assert.equal(position(r, 1000 + LEAD + 5000), 5000);
});

test("solo manda quien creó el Jam", () => {
  const r = playing();
  for (const t of ["pause", "play", "next", "prev", "seek", "jump"]) assert.throws(() => handle(r, guest, { t, id: 2, ms: 1 }, 2000), Refused, t);
  assert.throws(() => handle(r, guest, { t: "add", now: true, songs: [s(9)] }, 2000), Refused);
  assert.equal(handle(r, host, { t: "pause" }, 1000 + LEAD + 7000), "state");
  assert.equal(position(r, 99_999), 7000);
  handle(r, host, { t: "play" }, 50_000);
  assert.equal(position(r, 50_400), 7000);
  handle(r, host, { t: "seek", ms: 999_999_999 }, 50_000);
  assert.ok(position(r, 50_400) < 200_000);
});

test("al acabar empalma con la siguiente, y solo una vez", () => {
  const r = playing();
  const end = r.start + 200_000;
  assert.equal(handle(r, guest, { t: "ended", id: 1 }, r.start + 50_000), null, "no es verdad");
  assert.equal(handle(r, guest, { t: "ended", id: 1 }, end + 100), "queue");
  assert.equal(position(r, end + 100), 100);
  assert.equal(handle(r, host, { t: "ended", id: 1 }, end + 200), null, "ya se sabía");
  assert.equal(current(r).id, 2);
});

test("cuando se acaba la cola se para, y lo siguiente que llegue suena", () => {
  const r = playing();
  handle(r, host, { t: "jump", id: 3 }, 5000);
  handle(r, host, { t: "next" }, 6000);
  assert.equal(current(r), null);
  assert.equal(r.playing, false);
  handle(r, guest, { t: "add", songs: [s(4)] }, 9000);
  assert.equal(current(r).title, "Canción 4");
  assert.equal(r.playing, true);
});

test("poner ahora entra detrás de lo que suena", () => {
  const r = playing();
  handle(r, host, { t: "add", now: true, songs: [s(8), s(9)] }, 5000);
  assert.deepEqual(r.queue.map((x) => x.title.at(-1)), ["1", "8", "9", "2", "3"]);
  assert.equal(current(r).title, "Canción 8");
});

test("cada uno quita lo suyo; quien manda, lo de cualquiera", () => {
  const r = playing();
  handle(r, host, { t: "add", songs: [s(4)] }, 2000);
  assert.throws(() => handle(r, guest, { t: "remove", id: 4 }, 2000), Refused);
  assert.equal(handle(r, guest, { t: "remove", id: 2 }, 2000), "queue");
  assert.equal(handle(r, host, { t: "remove", id: 1 }, 2000), null, "la que suena no se quita");
  assert.equal(r.queue.length, 3 - 1 + 1);
});

test("no se cuela nada raro", () => {
  assert.equal(song({ ...s(1), uri: "https://example.org/x" }), null);
  assert.equal(song({ ...s(1), ms: "mucho" }), null);
  assert.equal(song(null), null);
  assert.equal(song({ ...s(1), cover: "https://example.org/espia.png" }).cover, undefined);
  assert.equal(song({ ...s(1), cover: "https://scdn.co.example.org/x" }).cover, undefined);
  assert.ok(song({ ...s(1), cover: "https://i.scdn.co/image/ab" }).cover);
  assert.equal(song({ ...s(1), twin: "javascript:x" }).twin, undefined);
  assert.equal(song({ ...s(1), twin: "youtube:track:abc-_123456" }).twin, "youtube:track:abc-_123456");
  assert.equal(nickname("  Ana\u0000\u202e  "), "Ana");
  assert.equal(nickname(5), "Alguien");
  assert.equal(nickname("x".repeat(99)).length, 24);
});

test("la cola tiene un límite", () => {
  const r = create("k");
  const many = { t: "add", songs: Array.from({ length: 150 }, (_, n) => s(n)) };
  handle(r, host, many, 0);
  assert.equal(r.queue.length, 100, "de cien en cien");
  handle(r, host, many, 0);
  assert.equal(r.queue.length, MAX_SONGS);
  assert.throws(() => handle(r, host, many, 0), Refused);
});

test("lo ya escuchado se va borrando", () => {
  const r = create("k");
  handle(r, host, { t: "add", songs: Array.from({ length: 40 }, (_, n) => s(n)) }, 0);
  for (let i = 0; i < 30; i++) handle(r, host, { t: "next" }, 0);
  assert.equal(current(r).title, "Canción 30");
  assert.equal(r.at, 10);
});

test("la clave no sale nunca", () => {
  const r = playing();
  assert.ok(!JSON.stringify([view(r, [{ ...host, session: "secreta", creator: true }], 0), list(r)]).match(/secreta|"key"|creator/));
});
