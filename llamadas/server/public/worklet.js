// Procesador de audio: RNNoise (WASM) en tramas de 480 muestras a 48 kHz.
import createRNNWasmModuleSync from './vendor/rnnoise-sync.js';
const FRAME = 480;

class VozLimpiaDenoiser extends AudioWorkletProcessor {
  constructor() {
    super();
    this.m = createRNNWasmModuleSync();
    this.st = this.m._rnnoise_create();
    this.ptr = this.m._malloc(FRAME * 4);
    this.inb = new Float32Array(FRAME);
    this.n = 0;
    this.q = new Float32Array(FRAME * 8);   // cola circular de salida
    this.qr = 0; this.qw = FRAME; this.qn = FRAME; // 10 ms de colchón inicial
    this.enabled = true;
    this.vad = 0; this.tick = 0;
    this.port.onmessage = (e) => { if ('enabled' in e.data) this.enabled = !!e.data.enabled; };
  }
  push(v) {
    if (this.qn >= this.q.length) return; // nunca debería llenarse
    this.q[this.qw] = v; this.qw = (this.qw + 1) % this.q.length; this.qn++;
  }
  frame() {
    if (this.enabled) {
      const h = this.m.HEAPF32, o = this.ptr >> 2;
      for (let i = 0; i < FRAME; i++) h[o + i] = this.inb[i] * 32768;
      this.vad = this.m._rnnoise_process_frame(this.st, this.ptr, this.ptr);
      const h2 = this.m.HEAPF32;
      for (let i = 0; i < FRAME; i++) this.push(h2[o + i] / 32768);
    } else {
      for (let i = 0; i < FRAME; i++) this.push(this.inb[i]);
      this.vad = 0;
    }
    if (++this.tick % 10 === 0) this.port.postMessage({ vad: this.vad });
  }
  process(inputs, outputs) {
    const inp = inputs[0] && inputs[0][0];
    const outCh = outputs[0];
    if (!outCh || !outCh[0]) return true;
    if (inp) for (let i = 0; i < inp.length; i++) { this.inb[this.n++] = inp[i]; if (this.n === FRAME) { this.frame(); this.n = 0; } }
    const out = outCh[0];
    for (let i = 0; i < out.length; i++) {
      if (this.qn > 0) { out[i] = this.q[this.qr]; this.qr = (this.qr + 1) % this.q.length; this.qn--; } else out[i] = 0;
    }
    for (let c = 1; c < outCh.length; c++) outCh[c].set(out);
    return true;
  }
}
registerProcessor('vozlimpia-denoiser', VozLimpiaDenoiser);
