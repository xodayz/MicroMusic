// Lo justo de Cloudflare para ejecutar `src/index.js` tal cual en este PC, sin instalar nada.
//   node test/local.js [puerto]
import { createHash } from "node:crypto";
import { createServer } from "node:http";
import { registerHooks } from "node:module";

registerHooks({
  resolve: (name, context, next) => (name === "cloudflare:workers" ? { url: "stub:workers", shortCircuit: true } : next(name, context)),
  load: (url, context, next) =>
    url === "stub:workers"
      ? { format: "module", shortCircuit: true, source: "export class DurableObject { constructor(ctx, env) { this.ctx = ctx; this.env = env; } }" }
      : next(url, context),
});

/** La mitad del servidor de una conexión. */
class Socket {
  peer = null;
  open = true;
  data = null;
  waiting = [];
  send(text) {
    if (!this.open) throw new Error("cerrada");
    if (this.peer) this.peer.write(frame(1, Buffer.from(text)));
    else this.waiting.push(text);
  }
  close(code = 1000) {
    if (!this.open) return;
    this.open = false;
    const b = Buffer.alloc(2);
    b.writeUInt16BE(code);
    this.peer?.end(frame(8, b));
  }
  serializeAttachment(v) {
    this.data = JSON.stringify(v);
  }
  deserializeAttachment() {
    return this.data ? JSON.parse(this.data) : null;
  }
}

function frame(op, body) {
  const head = body.length < 126 ? Buffer.from([0x80 | op, body.length]) : Buffer.from([0x80 | op, 126, body.length >> 8, body.length & 255]);
  if (body.length > 65535) {
    const long = Buffer.alloc(10);
    long[0] = 0x80 | op;
    long[1] = 127;
    long.writeBigUInt64BE(BigInt(body.length), 2);
    return Buffer.concat([long, body]);
  }
  return Buffer.concat([head, body]);
}

/** Separa los mensajes de lo que va llegando. */
function reader(onFrame) {
  let buf = Buffer.alloc(0);
  return (chunk) => {
    buf = Buffer.concat([buf, chunk]);
    for (;;) {
      if (buf.length < 2) return;
      let [n, at] = [buf[1] & 127, 2];
      if (n === 126) [n, at] = [buf.length < 4 ? Infinity : buf.readUInt16BE(2), 4];
      else if (n === 127) [n, at] = [buf.length < 10 ? Infinity : Number(buf.readBigUInt64BE(2)), 10];
      if (buf.length < at + 4 + n) return;
      const mask = buf.subarray(at, at + 4);
      const body = Buffer.from(buf.subarray(at + 4, at + 4 + n)).map((b, i) => b ^ mask[i % 4]);
      onFrame(buf[0] & 15, body);
      buf = buf.subarray(at + 4 + n);
    }
  };
}

const RealResponse = globalThis.Response;
globalThis.Response = class extends RealResponse {
  constructor(body, init = {}) {
    super(body, init.status === 101 ? {} : init);
    this.webSocket = init.webSocket;
  }
  static json(v) {
    return new globalThis.Response(JSON.stringify(v), { headers: { "content-type": "application/json" } });
  }
};
globalThis.WebSocketPair = function () {
  const s = new Socket();
  return { 0: s, 1: s };
};
globalThis.WebSocketRequestResponsePair = class {
  constructor(ask, reply) {
    Object.assign(this, { ask, reply });
  }
};

function room(Room, env) {
  const saved = new Map();
  let timer, auto;
  const state = {
    sockets: [],
    ready: Promise.resolve(),
    storage: {
      get: async (k) => (saved.has(k) ? JSON.parse(saved.get(k)) : undefined),
      put: async (k, v) => void saved.set(k, JSON.stringify(v)),
      deleteAll: async () => saved.clear(),
      setAlarm: async (at) => {
        clearTimeout(timer);
        timer = setTimeout(() => it.alarm(), at - Date.now()).unref();
      },
      deleteAlarm: async () => clearTimeout(timer),
    },
    blockConcurrencyWhile: (f) => (state.ready = f()),
    setWebSocketAutoResponse: (p) => (auto = p),
    acceptWebSocket: (ws) => state.sockets.push(ws),
    getWebSockets: () => state.sockets.filter((s) => s.open),
  };
  // Como al despertar: el objeto se crea de nuevo en cada mensaje y solo queda lo guardado.
  let it = new Room(state, env);
  const wake = async () => {
    it = new Room(state, env);
    await state.ready;
    return it;
  };
  return {
    open: async (key) => (await wake()).open(key),
    fetch: async (r) => (await wake()).fetch(r),
    attach(ws, peer) {
      ws.peer = peer;
      ws.waiting.forEach((t) => ws.send(t));
      const gone = async () => {
        if (ws.gone) return;
        ws.gone = true;
        ws.open = false;
        await (await wake()).webSocketClose(ws);
      };
      peer.on("data", reader(async (op, body) => {
        if (op === 8) return peer.end();
        const text = body.toString();
        if (auto && text === auto.ask) return ws.send(auto.reply);
        if (ws.open) await (await wake()).webSocketMessage(ws, text);
      }));
      peer.on("close", gone);
      peer.on("error", gone);
    },
    drop: () => state.getWebSockets().forEach((s) => s.peer.destroy()),
  };
}

/** Arranca el servidor. `drop` corta todas las conexiones, como un fallo de red. */
export async function start(port = 0) {
  const { default: worker, Room } = await import("../src/index.js");
  const rooms = new Map();
  const env = {
    ROOMS: {
      idFromName: (n) => n,
      get: (id) => rooms.get(id) ?? rooms.set(id, room(Room, env)).get(id),
    },
  };
  const ask = (req) => worker.fetch(new Request(`http://jam${req.url}`, { method: req.method, headers: { Upgrade: req.headers.upgrade ?? "", "User-Agent": req.headers["user-agent"] ?? "" } }), env);
  const http = createServer(async (req, res) => {
    const r = await ask(req);
    const text = await r.text();
    if (process.env.VER) console.log(text);
    res.writeHead(r.status, Object.fromEntries(r.headers)).end(text);
  });
  http.on("upgrade", async (req, peer) => {
    const r = await ask(req);
    if (!r.webSocket) return peer.end(`HTTP/1.1 ${r.status} No\r\nContent-Length: 0\r\n\r\n`);
    const accept = createHash("sha1").update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest("base64");
    peer.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
    env.ROOMS.get(req.url.split("/").pop()).attach(r.webSocket, peer);
  });
  await new Promise((ok) => http.listen(port, "127.0.0.1", ok));
  const drop = () => rooms.forEach((r) => r.drop());
  const stop = () => {
    drop();
    http.close();
    http.closeAllConnections();
  };
  return { port: http.address().port, drop, stop };
}

if (process.argv[1]?.endsWith("local.js")) {
  const { port, drop } = await start(Number(process.argv[2] ?? 8787));
  console.log(`http://127.0.0.1:${port}`);
  // Con «0» lo maneja una prueba: «corta» simula un fallo de red; al cerrar la entrada, termina.
  if (process.argv[2] === "0") process.stdin.on("data", (d) => String(d).includes("corta") && drop()).on("end", () => process.exit());
}
