import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { start } from "./local.js";

let server;
before(async () => (server = await start()));
after(() => server.stop());

const create = async () => (await fetch(`http://127.0.0.1:${server.port}/rooms`, { method: "POST" })).json();

/** Alguien en la sala. `next(f)` espera el primer mensaje que cumpla `f`. */
async function enter(code, hello) {
  const ws = new WebSocket(`ws://127.0.0.1:${server.port}/rooms/${code}`);
  const [seen, waits] = [[], []];
  ws.onmessage = (e) => {
    seen.push(e.data === "pong" ? { t: "pong" } : JSON.parse(e.data));
    waits.splice(0).forEach((f) => f());
  };
  await new Promise((ok, no) => ((ws.onopen = ok), (ws.onerror = no)));
  const me = {
    ws,
    say: (m) => ws.send(typeof m === "string" ? m : JSON.stringify(m)),
    async next(f) {
      for (let i = 0; i < 100; i++) {
        const at = seen.findIndex(f);
        if (at >= 0) return seen.splice(0, at + 1).pop();
        await Promise.race([new Promise((ok) => waits.push(ok)), new Promise((ok) => setTimeout(ok, 50))]);
      }
      throw new Error("no llegó");
    },
    closed: new Promise((ok) => (ws.onclose = (e) => ok(e.code))),
  };
  if (hello) me.say({ t: "hello", ...hello });
  return me;
}
const song = { uri: "spotify:track:abcdefgh", title: "Una", artists: "Lía", ms: 200_000 };
const state = (n) => (m) => m.t === "state" && m.members.length === n;

test("crear, entrar, poner música y salir", async () => {
  const { code, key } = await create();
  assert.match(code, /^[A-Z2-9]{6}$/);
  const ana = await enter(code, { name: "Ana", key, session: "a" });
  await ana.next(state(1));
  const beto = await enter(code, { name: "Beto", session: "b" });
  const both = await ana.next(state(2));
  assert.deepEqual(both.members.map((m) => [m.name, m.host]), [["Ana", true], ["Beto", false]]);
  assert.ok(!JSON.stringify(both).includes(key));

  beto.say({ t: "add", songs: [song] });
  const queue = await ana.next((m) => m.t === "queue" && m.songs.length);
  assert.equal(queue.songs[0].by, "Beto");
  assert.equal((await ana.next((m) => m.t === "state")).playing, true);
  beto.say({ t: "pause" });
  assert.match((await beto.next((m) => m.t === "no")).why, /quien creó/);
  ana.say({ t: "pause" });
  await beto.next((m) => m.t === "state" && !m.playing);

  beto.say("ping");
  await beto.next((m) => m.t === "pong");
  beto.say({ t: "time", c: 5 });
  assert.equal((await beto.next((m) => m.t === "time")).c, 5);

  // Se va quien mandaba: sigue el otro, con su cola.
  ana.ws.close();
  const alone = await beto.next(state(1));
  assert.equal(alone.members[0].host, true);
  // Y si vuelve, manda otra vez.
  const again = await enter(code, { name: "Ana", key, session: "a" });
  const back = await again.next(state(2));
  assert.equal(back.members.find((m) => m.host).name, "Ana");
});

test("al volver tras un corte se conserva el sitio", async () => {
  const { code, key } = await create();
  const first = await enter(code, { name: "Ana", key, session: "misma" });
  const id = (await first.next((m) => m.t === "you")).id;
  const second = await enter(code, { name: "Ana", key, session: "misma" });
  assert.equal((await second.next((m) => m.t === "you")).id, id);
  assert.equal((await second.next((m) => m.t === "state")).members.length, 1);
  assert.equal(await first.closed, 1000);
});

test("cierra la puerta a lo que no toca", async () => {
  const get = (path) => fetch(`http://127.0.0.1:${server.port}${path}`).then((r) => r.status);
  assert.equal(await get("/"), 404);
  assert.equal(await get("/rooms"), 404);
  await assert.rejects(enter("ZZZZZZ"), "no existe");
  const { code } = await create();
  const rude = await enter(code);
  rude.say({ t: "pause" });
  assert.equal(await rude.closed, 1008, "sin presentarse");
  const noisy = await enter(code, { name: "x" });
  for (let i = 0; i < 60; i++) noisy.say({ t: "time", c: i });
  assert.equal(await noisy.closed, 1008, "demasiados mensajes");
  const full = await Promise.all(Array.from({ length: 12 }, (_, i) => enter(code, { name: `n${i}` })));
  await assert.rejects(enter(code), "lleno");
  full.forEach((f) => f.ws.close());
});

test("cada uno dice en qué servicio escucha", async () => {
  const { code, key } = await create();
  const ana = await enter(code, { name: "Ana", key, session: "a", on: ["youtube", "spotify", "<b>"] });
  await ana.next(state(1));
  await enter(code, { name: "Beto", session: "b" });
  const both = await ana.next(state(2));
  assert.deepEqual(both.members.map((m) => m.on), [["spotify", "youtube"], []]);
});

test("la página de una invitación", async () => {
  const open = (path, agent = "Windows") => fetch(`http://127.0.0.1:${server.port}${path}`, { headers: { "User-Agent": agent } });
  const r = await open("/j/abc234");
  const html = await r.text();
  assert.equal(r.status, 200);
  assert.match(r.headers.get("content-type"), /text\/html/);
  assert.match(r.headers.get("content-security-policy"), /default-src 'none'/);
  assert.ok(html.includes('href="micromusic://jam/ABC234"'));
  assert.ok(!(await (await open("/j/ABC234", "iPhone Mobile")).text()).includes("micromusic://"));
  for (const bad of ["/j/", "/j/ABC", "/j/%3Cscript%3E", "/j/ABC23O"]) {
    const b = await open(bad);
    assert.equal(b.status, 404, bad);
    assert.ok(!(await b.text()).toLowerCase().includes("<script"));
  }
});
