import { DurableObject } from "cloudflare:workers";
import { broken, invite } from "./page.js";
import * as rules from "./room.js";

/** Sin letras que se confundan al dictarlas (0/O, 1/I/L…). */
const LETTERS = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const CODE = /^[A-HJKMNP-Z2-9]{6}$/;
const HOUR = 3600_000;
/** Mensajes que se aceptan de cada uno cada 10 segundos. */
const RATE = 40;

function random(length) {
  const bytes = crypto.getRandomValues(new Uint8Array(length));
  return Array.from(bytes, (b) => LETTERS[b % LETTERS.length]).join("");
}

export default {
  async fetch(request, env) {
    const { pathname } = new URL(request.url);
    const room = (code) => env.ROOMS.get(env.ROOMS.idFromName(code));
    if (pathname === "/rooms" && request.method === "POST") {
      const key = random(24);
      for (let i = 0; i < 4; i++) {
        const code = random(6);
        if (await room(code).open(key)) return Response.json({ code, key });
      }
      return new Response("Prueba otra vez", { status: 503 });
    }
    const guest = pathname.match(/^\/j\/([^/]*)\/?$/)?.[1].toUpperCase();
    if (guest !== undefined) return CODE.test(guest) ? invite(guest, request.headers.get("User-Agent") ?? "") : broken();
    const code = pathname.match(/^\/rooms\/(\w+)$/)?.[1];
    if (code && CODE.test(code) && request.headers.get("Upgrade") === "websocket") return room(code).fetch(request);
    return new Response("No hay nada aquí", { status: 404 });
  },
};

/** Una sala. Entre mensaje y mensaje se duerme: lo que haga falta después va a `storage`. */
export class Room extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    ctx.blockConcurrencyWhile(async () => {
      this.room = await ctx.storage.get("room");
    });
    // Los latidos los contesta Cloudflare sin despertar la sala.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  async open(key) {
    if (this.room) return false;
    this.room = rules.create(key);
    await this.ctx.storage.put("room", this.room);
    // Por si nadie llega a entrar.
    await this.ctx.storage.setAlarm(Date.now() + HOUR);
    return true;
  }

  async fetch() {
    if (!this.room) return new Response("Ese Jam no existe", { status: 404 });
    if (this.ctx.getWebSockets().length >= rules.MAX_MEMBERS) return new Response("El Jam está lleno", { status: 409 });
    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server);
    return new Response(null, { status: 101, webSocket: client });
  }

  /** Quien está dentro. Manda quien creó la sala o, si no está, el más antiguo. */
  members(except) {
    const all = this.ctx
      .getWebSockets()
      .filter((ws) => ws !== except)
      .map((ws) => ({ ws, ...ws.deserializeAttachment() }))
      .filter((m) => m.id)
      .sort((a, b) => a.since - b.since);
    const boss = all.find((m) => m.creator) ?? all[0];
    return all.map((m) => ({ ...m, host: m === boss }));
  }

  tell(what, members) {
    const now = Date.now();
    const out = what === "queue" ? [rules.list(this.room)] : [];
    out.push(rules.view(this.room, members, now));
    for (const m of members) for (const o of out) send(m.ws, o);
  }

  async webSocketMessage(ws, data) {
    const now = Date.now();
    const me = ws.deserializeAttachment() ?? {};
    if (typeof data !== "string" || data.length > 100_000 || !this.room) return ws.close(1008, "no");
    if (now - (me.window ?? 0) > 10_000) [me.window, me.count] = [now, 0];
    if (++me.count > RATE) return ws.close(1008, "demasiado seguido");
    let msg;
    try {
      msg = JSON.parse(data);
    } catch {
      return ws.close(1008, "no");
    }
    if (msg?.t === "time") {
      ws.serializeAttachment(me);
      return send(ws, { t: "time", c: msg.c, s: now });
    }
    if (!me.id) {
      if (msg?.t !== "hello") return ws.close(1008, "no");
      // Al volver tras un corte, se queda en su sitio y fuera la conexión vieja.
      const session = typeof msg.session === "string" ? msg.session.slice(0, 40) : "";
      const old = session && this.members(ws).find((m) => m.session === session);
      const id = rules.identify(this.room, session, crypto.randomUUID().slice(0, 8));
      if (old) {
        old.ws.serializeAttachment({});
        old.ws.close(1000, "otra vez");
      }
      const creator = typeof msg.key === "string" && msg.key === this.room.key;
      ws.serializeAttachment({ ...me, id, session, creator, name: rules.nickname(msg.name), on: rules.services(msg.on), since: old?.since ?? now });
      await this.ctx.storage.put("room", this.room);
      await this.ctx.storage.deleteAlarm();
      send(ws, { t: "you", id });
      send(ws, rules.list(this.room));
      return this.tell("state", this.members());
    }
    ws.serializeAttachment(me);
    const members = this.members();
    const who = members.find((m) => m.ws === ws);
    if (!who) return;
    try {
      const changed = rules.handle(this.room, who, msg, now);
      if (!changed) return;
      await this.ctx.storage.put("room", this.room);
      this.tell(changed, members);
    } catch (e) {
      if (!(e instanceof rules.Refused)) throw e;
      send(ws, { t: "no", why: e.message });
    }
  }

  async webSocketClose(ws) {
    const left = this.members(ws);
    if (left.length) return this.tell("state", left);
    await this.ctx.storage.setAlarm(Date.now() + HOUR);
  }

  async webSocketError(ws) {
    await this.webSocketClose(ws);
  }

  async alarm() {
    if (this.members().length) return;
    this.room = undefined;
    await this.ctx.storage.deleteAll();
  }
}

function send(ws, msg) {
  try {
    ws.send(JSON.stringify(msg));
  } catch {
    // Se está cerrando.
  }
}
