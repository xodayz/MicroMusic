// Genera el logo de MicroMusic (SVG, PNG e ICO) sin dependencias: `node assets/generar-logo.js`
// Idea: una "M" hecha con las barras de un ecualizador; la barra central se reduce a un
// punto, lo "micro" del nombre.
const fs = require("fs"), path = require("path"), zlib = require("zlib");
const dir = __dirname;
const CREAM = [0xf6, 0xf1, 0xe6], AMBER = [0xff, 0xb4, 0x54];
// Lienzo de 512. Barras: x del centro, y inicial, y final (extremos redondeados), color.
const W = 52;
const BARS = [
  [112, 138, 374, CREAM], [184, 172, 296, CREAM],
  [256, 306, 306, AMBER],
  [328, 172, 296, CREAM], [400, 138, 374, CREAM],
].map(([x, a, b, c]) => ({ x, a: a + (a === b ? 0 : W / 2), b: b - (a === b ? 0 : W / 2), c, r: a === b ? 32 : W / 2 }));
const RADIUS = 116;

const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 512" role="img" aria-label="MicroMusic">
  <defs><linearGradient id="f" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#6a4be8"/><stop offset="1" stop-color="#2a1c66"/></linearGradient></defs>
  <rect width="512" height="512" rx="${RADIUS}" fill="url(#f)"/>
${BARS.map(b => `  <rect x="${b.x - b.r}" y="${b.a - b.r}" width="${b.r * 2}" height="${b.b - b.a + b.r * 2}" rx="${b.r}" fill="rgb(${b.c})"/>`).join("\n")}
</svg>\n`;
fs.writeFileSync(path.join(dir, "logo.svg"), svg);

const A = [0x6a, 0x4b, 0xe8], B = [0x2a, 0x1c, 0x66];
function render(n) {
  const px = Buffer.alloc(n * n * 4), s = 512 / n, aa = s; // borde suave de un píxel
  const cov = d => Math.max(0, Math.min(1, 0.5 - d / aa));
  for (let j = 0; j < n; j++) for (let i = 0; i < n; i++) {
    const x = (i + 0.5) * s, y = (j + 0.5) * s;
    const qx = Math.abs(x - 256) - 256 + RADIUS, qy = Math.abs(y - 256) - 256 + RADIUS;
    const d = Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - RADIUS;
    const t = (x + y) / 1024;
    let c = A.map((v, k) => v + (B[k] - v) * t);
    for (const b of BARS) {
      const cy = Math.max(b.a, Math.min(b.b, y));
      const k = cov(Math.hypot(x - b.x, y - cy) - b.r);
      c = c.map((v, m) => v + (b.c[m] - v) * k);
    }
    const o = (j * n + i) * 4;
    px[o] = c[0]; px[o + 1] = c[1]; px[o + 2] = c[2]; px[o + 3] = cov(d) * 255;
  }
  return px;
}
const crcT = [...Array(256)].map((_, n) => { for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1; return n >>> 0; });
const crc = b => { let c = ~0; for (const v of b) c = crcT[(c ^ v) & 255] ^ (c >>> 8); return ~c >>> 0; };
function png(n) {
  const px = render(n), raw = Buffer.alloc(n * (n * 4 + 1));
  for (let j = 0; j < n; j++) px.copy(raw, j * (n * 4 + 1) + 1, j * n * 4, (j + 1) * n * 4);
  const chunk = (t, d) => { const b = Buffer.concat([Buffer.from(t), d]), l = Buffer.alloc(4), c = Buffer.alloc(4); l.writeUInt32BE(d.length); c.writeUInt32BE(crc(b)); return Buffer.concat([l, b, c]); };
  const h = Buffer.alloc(13); h.writeUInt32BE(n, 0); h.writeUInt32BE(n, 4); h[8] = 8; h[9] = 6;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", h), chunk("IDAT", zlib.deflateSync(raw, { level: 9 })), chunk("IEND", Buffer.alloc(0))]);
}
fs.writeFileSync(path.join(dir, "logo.png"), png(512));
fs.writeFileSync(path.join(dir, "icon-128.png"), png(128));
const sizes = [16, 24, 32, 48, 64, 256], imgs = sizes.map(png), head = Buffer.alloc(6 + 16 * sizes.length);
head.writeUInt16LE(1, 2); head.writeUInt16LE(sizes.length, 4);
let off = head.length;
sizes.forEach((n, i) => { const o = 6 + i * 16; head[o] = head[o + 1] = n & 255; head.writeUInt16LE(1, o + 4); head.writeUInt16LE(32, o + 6); head.writeUInt32LE(imgs[i].length, o + 8); head.writeUInt32LE(off, o + 12); off += imgs[i].length; });
fs.writeFileSync(path.join(dir, "icon.ico"), Buffer.concat([head, ...imgs]));
// hoja de prueba a tamaños reales
if (process.argv[2]) fs.writeFileSync(process.argv[2], png(+process.argv[3] || 32));
