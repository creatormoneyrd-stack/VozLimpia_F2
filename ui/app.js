const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);
let cfg = null;
let saveTimer = null;

const DB_MIN = -70, DB_MAX = -10;
const pct = (db) => Math.max(0, Math.min(100, (db - DB_MIN) / (DB_MAX - DB_MIN) * 100));

function render() {
  $('power').classList.toggle('off', !cfg.enabled);
  $('state').textContent = cfg.enabled ? 'Filtro ACTIVADO' : 'Filtro DESACTIVADO';
  $('input').value = cfg.input;
  document.querySelectorAll('#engine button').forEach(b => b.classList.toggle('on', +b.dataset.v === cfg.engine));
  $('strength').value = Math.round(cfg.strength * 100);
  $('strengthV').textContent = Math.round(cfg.strength * 100) + '%';
  $('gate_on').checked = cfg.gate_on;
  $('gate_db').value = cfg.gate_db;
  $('gateV').textContent = cfg.gate_db + ' dB';
  $('thr').style.left = pct(cfg.gate_db) + '%';
  $('monitor').checked = cfg.monitor;
  $('autostart').checked = cfg.autostart;
}

function save(now) {
  render();
  clearTimeout(saveTimer);
  const go = () => invoke('set_config', { cfg }).catch(e => showErr(String(e)));
  now ? go() : (saveTimer = setTimeout(go, 120));
}

function showErr(msg) {
  $('err').textContent = msg;
  $('err').classList.toggle('hidden', !msg);
}

async function loadDevices() {
  const d = await invoke('get_devices');
  const sel = $('input');
  sel.innerHTML = '<option value="">Predeterminado de Windows</option>' +
    d.inputs.map(n => `<option>${n.replace(/</g, '&lt;')}</option>`).join('');
  $('alert').classList.toggle('hidden', d.cable || cfg.monitor);
  sel.value = cfg.input;
}

async function init() {
  cfg = await invoke('get_config');
  await loadDevices();
  render();

  $('power').onclick = () => { cfg.enabled = !cfg.enabled; save(true); };
  $('input').onchange = (e) => { cfg.input = e.target.value; save(true); };
  document.querySelectorAll('#engine button').forEach(b =>
    b.onclick = () => { cfg.engine = +b.dataset.v; save(true); });
  $('strength').oninput = (e) => { cfg.strength = e.target.value / 100; save(); };
  $('gate_on').onchange = (e) => { cfg.gate_on = e.target.checked; save(true); };
  $('gate_db').oninput = (e) => { cfg.gate_db = +e.target.value; save(); };
  $('monitor').onchange = (e) => { cfg.monitor = e.target.checked; save(true); loadDevices(); };
  $('autostart').onchange = (e) => { cfg.autostart = e.target.checked; save(true); };
  $('input').onfocus = loadDevices;

  $('btnCable').onclick = async () => {
    const b = $('btnCable');
    b.disabled = true; b.textContent = 'Instalando… acepta el permiso de Windows';
    try {
      const msg = await invoke('install_cable');
      b.textContent = 'Instalado';
      $('alert').querySelector('p').textContent = msg;
    } catch (e) {
      b.disabled = false; b.textContent = 'Instalar micrófono virtual';
      showErr(String(e));
    }
  };

  $('ver').textContent = 'v' + await invoke('app_version');
  const showUpd = (u) => {
    if (!u.available) return;
    $('updV').textContent = u.available;
    $('upd').classList.remove('hidden');
  };
  await listen('update', (e) => showUpd(e.payload));
  $('chk').onclick = async (ev) => {
    ev.preventDefault();
    $('chk').textContent = 'Buscando…';
    try {
      const u = await invoke('check_update');
      $('chk').textContent = u.available ? 'Hay actualización' : 'Estás al día';
      showUpd(u);
    } catch (e) { $('chk').textContent = 'Buscar actualizaciones'; showErr('Actualización: ' + e); }
  };
  $('btnUpd').onclick = async () => {
    $('btnUpd').disabled = true; $('btnUpd').textContent = 'Instalando…';
    try { await invoke('install_update'); }
    catch (e) { $('btnUpd').disabled = false; $('btnUpd').textContent = 'Actualizar'; showErr('Actualización: ' + e); }
  };

  await listen('config', (e) => { cfg = e.payload; render(); });
  await listen('meter', (e) => {
    const m = e.payload;
    $('lvl').style.width = pct(m.level_db) + '%';
    $('lvl').classList.toggle('closed', cfg.gate_on && !m.gate_open);
    $('cpu').textContent = m.running ? m.cpu.toFixed(1) + '%' : '–';
    $('lat').textContent = m.running ? Math.round(m.latency_ms) + ' ms' : '–';
    $('eng').textContent = !m.enabled ? 'Sin filtro' : (m.engine === 1 ? 'DeepFilterNet' : 'RNNoise');
    $('sub').textContent = m.running
      ? (cfg.monitor ? 'Escuchándote en tus audífonos' : 'Enviando a CABLE Output')
      : 'Detenido';
    showErr(m.error);
  });
}

init().catch(e => showErr(String(e)));
