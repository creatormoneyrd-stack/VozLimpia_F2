// VozLimpia Llamadas — servidor de señalización (B1)
// Sirve el cliente web, crea salas, emite credenciales TURN temporales y retransmite señalización WebRTC.
// El audio NUNCA pasa por aquí: va cifrado de dispositivo a dispositivo (o vía coturn).
'use strict';
const http = require('http');
const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { WebSocketServer } = require('ws');

const CFG = {
  port: +(process.env.PORT || 8090),
  host: process.env.HOST || '127.0.0.1',
  domain: process.env.DOMAIN || 'localhost',
  turnSecret: process.env.TURN_SECRET || '',
  turnHost: process.env.TURN_HOST || process.env.DOMAIN || '',
  publicDir: path.join(__dirname, 'public'),
  roomTtlMs: 2 * 3600 * 1000,       // sala caduca a las 2 h
  maxRooms: 500,
  maxMsgBytes: 64 * 1024,
  rate: { windowMs: 60_000, maxApi: 30, maxWsMsgs: 300 },
  trustProxy: process.env.TRUST_PROXY !== '0',
};

// ---------------- utilidades ----------------
const ALPH = 'abcdefghjkmnpqrstuvwxyz23456789'; // sin caracteres confusos
const roomCode = () => Array.from(crypto.randomBytes(12), b => ALPH[b % ALPH.length]).join('').replace(/(.{4})(?=.)/g, '$1-');
const validCode = c => typeof c === 'string' && /^[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}$/.test(c);
// Solo Apache (127.0.0.1) puede conectar: la ÚLTIMA IP de X-Forwarded-For la añade Apache y no la controla el cliente
const clientIp = req => (CFG.trustProxy && (req.headers['x-forwarded-for'] || '').split(',').pop().trim()) || req.socket.remoteAddress || '?';

// Limitador simple por IP
const hits = new Map();
function limited(ip, kind, max) {
  const k = kind + ':' + ip, now = Date.now();
  let h = hits.get(k);
  if (!h || now - h.t > CFG.rate.windowMs) { h = { t: now, n: 0 }; hits.set(k, h); }
  return ++h.n > max;
}
setInterval(() => { const now = Date.now(); for (const [k, h] of hits) if (now - h.t > CFG.rate.windowMs) hits.delete(k); }, 60_000).unref();

// Credenciales TURN temporales (TURN REST API, compatible con coturn use-auth-secret)
function turnCredentials(room) {
  const ice = [{ urls: ['stun:stun.l.google.com:19302'] }];
  if (CFG.turnSecret && CFG.turnHost) {
    const username = `${Math.floor(Date.now() / 1000) + 4 * 3600}:${room || 'vl'}`;
    const credential = crypto.createHmac('sha1', CFG.turnSecret).update(username).digest('base64');
    ice.push({ urls: [`stun:${CFG.turnHost}:3478`] });
    ice.push({ urls: [`turn:${CFG.turnHost}:3478?transport=udp`, `turn:${CFG.turnHost}:3478?transport=tcp`, `turns:${CFG.turnHost}:5349?transport=tcp`], username, credential });
  }
  return ice;
}

// ---------------- salas ----------------
const rooms = new Map(); // code -> { created, peers:Set<ws> }
setInterval(() => {
  const now = Date.now();
  for (const [c, r] of rooms) if (now - r.created > CFG.roomTtlMs || (r.peers.size === 0 && now - r.created > 15 * 60_000)) {
    for (const p of r.peers) p.close(4000, 'sala caducada');
    rooms.delete(c);
  }
}, 30_000).unref();

// ---------------- HTTP ----------------
const MIME = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8',
  '.json': 'application/json', '.png': 'image/png', '.svg': 'image/svg+xml', '.wasm': 'application/wasm', '.webmanifest': 'application/manifest+json' };
const SEC_HEADERS = {
  'X-Content-Type-Options': 'nosniff',
  'Referrer-Policy': 'no-referrer',
  'X-Frame-Options': 'DENY',
  'Permissions-Policy': 'microphone=(self), camera=()',
  'Content-Security-Policy': "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; connect-src 'self' wss: ws:; img-src 'self' data:; media-src 'self' blob:",
};

function send(res, code, body, type = 'application/json') {
  res.writeHead(code, { 'Content-Type': type, 'Cache-Control': 'no-store', ...SEC_HEADERS });
  res.end(typeof body === 'string' || Buffer.isBuffer(body) ? body : JSON.stringify(body));
}

const server = http.createServer((req, res) => {
  const ip = clientIp(req);
  const url = new URL(req.url, 'http://x');

  if (url.pathname.startsWith('/api/')) {
    if (limited(ip, 'api', CFG.rate.maxApi)) return send(res, 429, { error: 'Demasiadas peticiones' });
    if (url.pathname === '/api/health') return send(res, 200, { ok: true, rooms: rooms.size, turn: !!CFG.turnSecret });
    if (url.pathname === '/api/room' && req.method === 'POST') {
      if (rooms.size >= CFG.maxRooms) return send(res, 503, { error: 'Servidor lleno, intenta luego' });
      let c; do { c = roomCode(); } while (rooms.has(c));
      rooms.set(c, { created: Date.now(), peers: new Set() });
      return send(res, 200, { room: c });
    }
    if (url.pathname === '/api/ice') {
      const room = url.searchParams.get('room');
      if (!validCode(room) || !rooms.has(room)) return send(res, 404, { error: 'Sala no existe' });
      return send(res, 200, { iceServers: turnCredentials(room) });
    }
    return send(res, 404, { error: 'No encontrado' });
  }

  // Archivos estáticos (sin salir de public/)
  let p = decodeURIComponent(url.pathname);
  if (p === '/' || /^\/[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}$/.test(p)) p = '/index.html';
  const file = path.normalize(path.join(CFG.publicDir, p));
  if (!file.startsWith(CFG.publicDir + path.sep)) return send(res, 403, 'Prohibido', 'text/plain');
  fs.readFile(file, (err, data) => {
    if (err) return send(res, 404, 'No encontrado', 'text/plain');
    res.writeHead(200, { 'Content-Type': MIME[path.extname(file)] || 'application/octet-stream',
      'Cache-Control': p.endsWith('.html') ? 'no-cache' : 'public, max-age=3600', ...SEC_HEADERS });
    res.end(data);
  });
});

// ---------------- WebSocket (señalización) ----------------
const wss = new WebSocketServer({ server, path: '/ws', maxPayload: CFG.maxMsgBytes });
wss.on('connection', (ws, req) => {
  const ip = clientIp(req);
  const origin = req.headers.origin || '';
  if (CFG.domain !== 'localhost' && origin && !origin.endsWith('://' + CFG.domain)) return ws.close(4003, 'origen no permitido');
  if (limited(ip, 'wsconn', 20)) return ws.close(4029, 'demasiadas conexiones');

  ws.room = null;
  ws.alive = true;
  ws.on('pong', () => { ws.alive = true; });

  ws.on('message', raw => {
    if (limited(ip, 'wsmsg', CFG.rate.maxWsMsgs)) return ws.close(4029, 'demasiados mensajes');
    let m; try { m = JSON.parse(raw); } catch { return; }
    if (!m || typeof m.t !== 'string') return;

    if (m.t === 'join') {
      if (ws.room || !validCode(m.room)) return ws.send(JSON.stringify({ t: 'error', msg: 'Código inválido' }));
      const r = rooms.get(m.room);
      if (!r) return ws.send(JSON.stringify({ t: 'error', msg: 'La sala no existe o caducó' }));
      if (r.peers.size >= 2) return ws.send(JSON.stringify({ t: 'error', msg: 'La sala está llena (máximo 2 personas)' }));
      r.peers.add(ws); ws.room = m.room;
      const initiator = r.peers.size === 2; // el segundo en entrar inicia la oferta
      ws.send(JSON.stringify({ t: 'joined', peers: r.peers.size, initiator }));
      for (const p of r.peers) if (p !== ws) p.send(JSON.stringify({ t: 'peer-joined' }));
      return;
    }
    // Retransmitir solo tipos de señalización conocidos al otro participante
    if (['offer', 'answer', 'ice', 'bye', 'state'].includes(m.t) && ws.room) {
      const r = rooms.get(ws.room);
      if (!r) return;
      const out = JSON.stringify({ t: m.t, sdp: m.sdp, cand: m.cand, state: m.state });
      for (const p of r.peers) if (p !== ws && p.readyState === 1) p.send(out);
    }
  });

  ws.on('close', () => {
    const r = ws.room && rooms.get(ws.room);
    if (r) {
      r.peers.delete(ws);
      for (const p of r.peers) if (p.readyState === 1) p.send(JSON.stringify({ t: 'peer-left' }));
    }
  });
});
// Detectar conexiones muertas
setInterval(() => { for (const ws of wss.clients) { if (!ws.alive) { ws.terminate(); continue; } ws.alive = false; ws.ping(); } }, 25_000).unref();

server.listen(CFG.port, CFG.host, () => {
  console.log(`VozLimpia Llamadas en http://${CFG.host}:${CFG.port} (dominio ${CFG.domain}, TURN ${CFG.turnSecret ? 'activo' : 'NO configurado'})`);
});
