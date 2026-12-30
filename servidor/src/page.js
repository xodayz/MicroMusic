// La página de una invitación. Sin JavaScript, sin cookies y sin nada de fuera.

const DOWNLOAD = "https://github.com/xodayz/MicroMusic/releases/latest/download/MicroMusic-Instalador.exe";

const LOGO = `<svg viewBox="0 0 512 512" width="64" height="64" aria-hidden="true"><defs><linearGradient id="f" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#6a4be8"/><stop offset="1" stop-color="#2a1c66"/></linearGradient></defs><rect width="512" height="512" rx="116" fill="url(#f)"/><g fill="#f6f1e6"><rect x="86" y="138" width="52" height="236" rx="26"/><rect x="158" y="172" width="52" height="124" rx="26"/><rect x="302" y="172" width="52" height="124" rx="26"/><rect x="374" y="138" width="52" height="236" rx="26"/></g><rect x="224" y="274" width="64" height="64" rx="32" fill="#ffb454"/></svg>`;

const STYLE = `*{box-sizing:border-box;margin:0}
body{min-height:100vh;display:grid;place-items:center;padding:24px;background:#15141c;color:#f3f1fa;font:16px/1.5 "Segoe UI",system-ui,sans-serif;text-align:center}
main{max-width:380px}
h1{margin:20px 0 6px;font-size:26px;line-height:1.25}
p{color:#b3aec4}
strong{display:block;margin:24px 0;font-size:36px;letter-spacing:.16em;text-indent:.16em}
.go{display:block;padding:14px 24px;border-radius:26px;background:#a088ff;color:#15141c;font-weight:600;text-decoration:none;transition:transform .16s ease-out}
.go:active{transform:scale(.98)}
.go:focus-visible,p a:focus-visible{outline:2px solid #f3f1fa;outline-offset:3px}
p a{color:#c3b4ff}
.less{margin-top:24px;font-size:14px}`;

const HEADERS = {
  "content-type": "text/html; charset=utf-8",
  "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
  "referrer-policy": "no-referrer",
  "x-content-type-options": "nosniff",
  "x-robots-tag": "noindex",
};

function page(title, body, status = 200) {
  const html = `<!doctype html><html lang="es"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${title}</title><meta property="og:title" content="${title}"><meta property="og:description" content="Escuchemos lo mismo a la vez, cada uno desde su cuenta."><meta property="og:site_name" content="MicroMusic"><style>${STYLE}</style></head><body><main>${LOGO}<h1>${title}</h1>${body}</main></body></html>`;
  return new Response(html, { status, headers: HEADERS });
}

/** `code` ya viene comprobado: solo letras y números. */
export function invite(code, agent) {
  const phone = /Android|iPhone|iPad|Mobile/i.test(agent);
  const how = phone
    ? "<p>MicroMusic es para Windows. Abre este enlace en tu PC.</p>"
    : `<a class="go" href="micromusic://jam/${code}">Abrir en MicroMusic</a><p class="less">¿No lo tienes? <a href="${DOWNLOAD}">Descarga MicroMusic</a>, instálalo y vuelve a este enlace.</p>`;
  return page("Te invitaron a un Jam", `<strong>${code}</strong>${how}`);
}

export function broken() {
  return page("Este enlace no es válido", "<p>Pide que te lo envíen otra vez.</p>", 404);
}
