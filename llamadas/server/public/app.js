// VozLimpia Llamadas — cliente web (B1)
'use strict';
const $ = (id) => document.getElementById(id);
const CODE_RE = /^[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}$/;

const S = {
  room: null, ws: null, pc: null, ctx: null, node: null, mic: null, out: null, analyser: null,
  remoteAudio: $('remote'), started: 0, timerId: 0, statsId: 0, wake: null, ice: null,
  pendingIce: [], hangingUp: false, muted: false, filter: true,
};

function show(sec) { $('home').hidden = sec !== 'home'; $('call').hidden = sec !== 'call'; }
function setStatus(t) { $('status').textContent = t; }
function showErr(t) { $('err').textContent = t || ''; $('err').hidden = !t; }

// ---------------- audio local con filtro ----------------
async function setupAudio() {
  S.mic = await navigator.mediaDevices.getUserMedia({
    audio: { echoCancellation: true, noiseSuppression: false, autoGainControl: true, channelCount: 1 },
  });
  S.ctx = new AudioContext({ sampleRate: 48000, latencyHint: 'interactive' });
  await S.ctx.audioWorklet.addModule('/worklet.js');
  const src = S.ctx.createMediaStreamSource(S.mic);
  S.node = new AudioWorkletNode(S.ctx, 'vozlimpia-denoiser', { numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [1] });
  S.out = S.ctx.createMediaStreamDestination();
  S.analyser = S.ctx.createAnalyser(); S.analyser.fftSize = 1024;
  src.connect(S.node); S.node.connect(S.out); S.node.connect(S.analyser);
  S.node.port.onmessage = (e) => { if ('vad' in e.data) $('vad').textContent = S.filter ? (e.data.vad > 0.5 ? 'voz detectada' : '') : 'sin filtro'; };
  const buf = new Float32Array(S.analyser.fftSize);
  (function meter() {
    if (!S.analyser) return;
    S.analyser.getFloatTimeDomainData(buf);
    let e = 0; for (const v of buf) e += v * v;
    const db = 20 * Math.log10(Math.max(Math.sqrt(e / buf.length), 1e-5));
    $('lvl').style.width = Math.max(0, Math.min(100, (db + 60) / 50 * 100)) + '%';
    requestAnimationFrame(meter);
  })();
}

// ---------------- WebRTC ----------------
function newPeer() {
  if (S.pc) S.pc.close();
  const pc = new RTCPeerConnection({ iceServers: S.ice, bundlePolicy: 'max-bundle' });
  S.pc = pc; S.pendingIce = [];
  S.out.stream.getAudioTracks().forEach((t) => pc.addTrack(t, S.out.stream));
  pc.onicecandidate = (e) => { if (e.candidate) sig({ t: 'ice', cand: e.candidate }); };
  pc.ontrack = (e) => {
    S.remoteAudio.srcObject = e.streams[0];
    S.remoteAudio.play().catch(() => { $('btnUnlock').hidden = false; });
  };
  pc.onconnectionstatechange = () => {
    const st = pc.connectionState;
    if (st === 'connected') { setStatus('En llamada'); $('invite').hidden = true; startTimer(); startStats(); }
    else if (st === 'disconnected') setStatus('Reconectando…');
    else if (st === 'failed') { setStatus('No se pudo conectar'); showErr('La red bloquea la conexión. Prueba con datos móviles o avisa al administrador (TURN).'); }
  };
  return pc;
}

async function makeOffer() {
  const pc = newPeer();
  setStatus('Conectando…');
  const offer = await pc.createOffer();
  await pc.setLocalDescription(offer);
  sig({ t: 'offer', sdp: pc.localDescription });
}

async function onOffer(sdp) {
  const pc = newPeer();
  setStatus('Conectando…');
  await pc.setRemoteDescription(sdp);
  for (const c of S.pendingIce) await pc.addIceCandidate(c).catch(() => {});
  S.pendingIce = [];
  const ans = await pc.createAnswer();
  await pc.setLocalDescription(ans);
  sig({ t: 'answer', sdp: pc.localDescription });
}

// ---------------- señalización ----------------
function sig(m) { if (S.ws && S.ws.readyState === 1) S.ws.send(JSON.stringify(m)); }

function connectWs() {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/ws');
    S.ws = ws;
    ws.onopen = () => { sig({ t: 'join', room: S.room }); resolve(); };
    ws.onerror = () => reject(new Error('No se pudo conectar al servidor'));
    ws.onclose = (e) => { if (!S.hangingUp && e.code >= 4000) showErr('Conexión cerrada: ' + (e.reason || e.code)); };
    ws.onmessage = async (ev) => {
      const m = JSON.parse(ev.data);
      try {
        if (m.t === 'error') { showErr(m.msg); setStatus('Error'); }
        else if (m.t === 'joined') {
          if (m.initiator) await makeOffer();
          else setStatus('Esperando a la otra persona…');
        }
        else if (m.t === 'peer-joined') setStatus('La otra persona está entrando…');
        else if (m.t === 'offer') await onOffer(m.sdp);
        else if (m.t === 'answer' && S.pc) {
          await S.pc.setRemoteDescription(m.sdp);
          for (const c of S.pendingIce) await S.pc.addIceCandidate(c).catch(() => {});
          S.pendingIce = [];
        }
        else if (m.t === 'ice') {
          if (S.pc && S.pc.remoteDescription) await S.pc.addIceCandidate(m.cand).catch(() => {});
          else S.pendingIce.push(m.cand);
        }
        else if (m.t === 'peer-left' || m.t === 'bye') {
          if (S.pc) { S.pc.close(); S.pc = null; }
          stopTimer(); setStatus('La otra persona colgó. Esperando…'); $('invite').hidden = false; $('net').textContent = '';
        }
      } catch (e) { showErr('Error de conexión: ' + e.message); }
    };
  });
}

// ---------------- UI de llamada ----------------
function startTimer() {
  if (S.timerId) return;
  S.started = Date.now();
  S.timerId = setInterval(() => {
    const s = Math.floor((Date.now() - S.started) / 1000);
    $('timer').textContent = String(Math.floor(s / 60)).padStart(2, '0') + ':' + String(s % 60).padStart(2, '0');
  }, 1000);
}
function stopTimer() { clearInterval(S.timerId); S.timerId = 0; clearInterval(S.statsId); S.statsId = 0; $('timer').textContent = '00:00'; }

function startStats() {
  if (S.statsId) return;
  S.statsId = setInterval(async () => {
    if (!S.pc) return;
    const rep = await S.pc.getStats();
    let rtt = null, lost = 0, recv = 0, relay = false;
    rep.forEach((r) => {
      if (r.type === 'candidate-pair' && r.state === 'succeeded' && r.nominated) {
        rtt = r.currentRoundTripTime;
        const lc = rep.get(r.localCandidateId);
        relay = lc && lc.candidateType === 'relay';
      }
      if (r.type === 'inbound-rtp' && r.kind === 'audio') { lost = r.packetsLost || 0; recv = r.packetsReceived || 0; }
    });
    const loss = recv ? (lost / (lost + recv) * 100) : 0;
    $('net').textContent = (rtt != null ? `Latencia ${Math.round(rtt * 1000)} ms · ` : '') + `Pérdida ${loss.toFixed(1)}% · ` + (relay ? 'vía servidor' : 'directo');
  }, 2000);
}

async function enterRoom(code) {
  showErr('');
  S.room = code; S.hangingUp = false;
  if (location.pathname !== '/' + code) history.pushState(null, '', '/' + code);
  show('call');
  const link = location.origin + '/' + code;
  $('link').textContent = link;
  try {
    setStatus('Activando micrófono…');
    await setupAudio();
    const r = await fetch('/api/ice?room=' + encodeURIComponent(code));
    if (!r.ok) throw new Error((await r.json()).error || 'Sala no válida');
    S.ice = (await r.json()).iceServers;
    await connectWs();
    try { S.wake = await navigator.wakeLock?.request('screen'); } catch {}
  } catch (e) {
    setStatus('Error');
    showErr(e.name === 'NotAllowedError' ? 'Necesitas permitir el micrófono para llamar.' : e.message);
  }
}

function hangUp() {
  S.hangingUp = true;
  sig({ t: 'bye' });
  if (S.pc) S.pc.close();
  if (S.ws) S.ws.close();
  if (S.mic) S.mic.getTracks().forEach((t) => t.stop());
  if (S.ctx) S.ctx.close();
  try { S.wake?.release(); } catch {}
  stopTimer();
  Object.assign(S, { pc: null, ws: null, mic: null, ctx: null, node: null, analyser: null, room: null });
  history.pushState(null, '', '/');
  $('invite').hidden = false;
  show('home');
}

// ---------------- eventos ----------------
$('btnNew').onclick = async () => {
  $('btnNew').disabled = true;
  try {
    const r = await fetch('/api/room', { method: 'POST' });
    const j = await r.json();
    if (!r.ok) throw new Error(j.error);
    await enterRoom(j.room);
  } catch (e) { showErr(e.message); }
  $('btnNew').disabled = false;
};
$('joinForm').onsubmit = (e) => {
  e.preventDefault();
  const c = $('code').value.trim().toLowerCase().replace(/\s+/g, '');
  const m = c.match(/[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}/);
  if (!m) return showErr('Código inválido. Formato: abcd-efgh-jkmn');
  enterRoom(m[0]);
};
$('btnCopy').onclick = async () => {
  try { await navigator.clipboard.writeText($('link').textContent); $('btnCopy').textContent = 'Copiado'; }
  catch { $('btnCopy').textContent = 'Selecciona y copia'; }
  setTimeout(() => { $('btnCopy').textContent = 'Copiar'; }, 2000);
};
$('btnWa').onclick = () => {
  const msg = 'Únete a mi llamada de VozLimpia (sin ruido): ' + $('link').textContent;
  window.open('https://wa.me/?text=' + encodeURIComponent(msg), '_blank', 'noopener');
};
$('btnMute').onclick = () => {
  S.muted = !S.muted;
  S.out?.stream.getAudioTracks().forEach((t) => { t.enabled = !S.muted; });
  $('btnMute').textContent = S.muted ? 'Activar mic' : 'Silenciar';
  $('btnMute').setAttribute('aria-pressed', S.muted);
  $('btnMute').classList.toggle('muted', S.muted);
};
$('btnFilter').onclick = () => {
  S.filter = !S.filter;
  S.node?.port.postMessage({ enabled: S.filter });
  $('btnFilter').textContent = 'Filtro: ' + (S.filter ? 'ON' : 'OFF');
  $('btnFilter').classList.toggle('on', S.filter);
};
$('btnHang').onclick = hangUp;
$('btnUnlock').onclick = () => { S.remoteAudio.play(); $('btnUnlock').hidden = true; };
window.addEventListener('beforeunload', () => sig({ t: 'bye' }));

// Entrar directo si la URL trae un código: requiere un toque para el micrófono/audio
(function route() {
  const c = location.pathname.slice(1);
  if (CODE_RE.test(c)) {
    $('code').value = c;
    $('btnNew').hidden = true;
    document.querySelector('.or').textContent = 'Te invitaron a una llamada';
    $('joinForm').querySelector('button').textContent = 'Entrar a la llamada';
  }
  show('home');
})();
