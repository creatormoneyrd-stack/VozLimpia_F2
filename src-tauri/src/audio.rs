// Captura micrófono -> motor -> compuerta -> salida (VB-Cable o audífonos)
use crate::engine::{Denoiser, Dfn, Rnn, FRAME};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SizedSample};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

const SR: u32 = 48_000;
const MAX_LAT_MS: usize = 60;
pub const CABLE_OUT_NAME: &str = "cable input"; // dispositivo de reproducción del cable

#[derive(Default)]
pub struct AtomicF32(AtomicU32);
impl AtomicF32 {
    pub fn get(&self) -> f32 { f32::from_bits(self.0.load(Relaxed)) }
    pub fn set(&self, v: f32) { self.0.store(v.to_bits(), Relaxed) }
}

#[derive(Default)]
pub struct Shared {
    pub enabled: AtomicBool,
    pub engine: AtomicU8, // 0 = RNNoise, 1 = DeepFilterNet
    pub strength: AtomicF32,
    pub gate_on: AtomicBool,
    pub gate_db: AtomicF32,
    // medidores
    pub level_db: AtomicF32,
    pub gate_open: AtomicBool,
    pub cpu: AtomicF32,
    pub latency_ms: AtomicF32,
    pub engine_active: AtomicU8,
    pub running: AtomicBool,
    pub error: Mutex<String>,
}
impl Shared {
    pub fn set_error(&self, e: impl Into<String>) { *self.error.lock().unwrap() = e.into(); }
}

pub struct Running { stop: mpsc::Sender<()> }
impl Drop for Running {
    fn drop(&mut self) { let _ = self.stop.send(()); }
}

fn is_cable(n: &str) -> bool { n.to_lowercase().contains("cable") }

pub fn list_inputs() -> Vec<String> {
    cpal::default_host().input_devices()
        .map(|it| it.filter_map(|d| d.name().ok()).filter(|n| !is_cable(n)).collect())
        .unwrap_or_default()
}

pub fn cable_present() -> bool {
    cpal::default_host().output_devices()
        .map(|mut it| it.any(|d| d.name().map(|n| n.to_lowercase().contains(CABLE_OUT_NAME)).unwrap_or(false)))
        .unwrap_or(false)
}

// Remuestreo lineal con estado
struct Resampler { ratio: f64, pos: f64, last: f32 }
impl Resampler {
    fn new(from: u32, to: u32) -> Self { Self { ratio: from as f64 / to as f64, pos: 0.0, last: 0.0 } }
    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if (self.ratio - 1.0).abs() < 1e-9 { out.extend_from_slice(input); return; }
        let n = input.len() as f64;
        loop {
            let i = self.pos.floor();
            if i + 1.0 >= n { break; }
            let f = (self.pos - i) as f32;
            let a = if i < 0.0 { self.last } else { input[i as usize] };
            let b = input[(i + 1.0) as usize];
            out.push(a + (b - a) * f);
            self.pos += self.ratio;
        }
        self.pos -= n;
        if let Some(&l) = input.last() { self.last = l; }
    }
}

/// Arranca el audio. `input`: nombre del micrófono (None = predeterminado). `monitor`: salida a audífonos.
pub fn start(shared: Arc<Shared>, input: Option<String>, monitor: bool) -> Result<Running, String> {
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();
    let sh = shared.clone();
    std::thread::Builder::new().name("audio".into()).spawn(move || {
        let r = open_streams(sh.clone(), input, monitor);
        match r {
            Ok(streams) => {
                let _ = init_tx.send(Ok(()));
                sh.running.store(true, Relaxed);
                let _ = stop_rx.recv(); // espera orden de parada
                drop(streams);
                sh.running.store(false, Relaxed);
            }
            Err(e) => { let _ = init_tx.send(Err(e)); }
        }
    }).map_err(|e| e.to_string())?;
    init_rx.recv().map_err(|e| e.to_string())??;
    Ok(Running { stop: stop_tx })
}

fn open_streams(sh: Arc<Shared>, input: Option<String>, monitor: bool) -> Result<(cpal::Stream, cpal::Stream), String> {
    let host = cpal::default_host();
    let in_dev = match &input {
        Some(n) if !n.is_empty() => host.input_devices().map_err(|e| e.to_string())?
            .find(|d| d.name().map(|x| &x == n).unwrap_or(false)),
        _ => {
            let d = host.default_input_device();
            match d {
                Some(ref x) if is_cable(&x.name().unwrap_or_default()) =>
                    host.input_devices().ok().and_then(|mut it| it.find(|x| !is_cable(&x.name().unwrap_or_default()))),
                _ => d,
            }
        }
    }.ok_or("Micrófono no encontrado")?;

    let out_dev = if monitor {
        host.default_output_device().ok_or("No hay salida de audio")?
    } else {
        host.output_devices().map_err(|e| e.to_string())?
            .find(|d| d.name().map(|n| n.to_lowercase().contains(CABLE_OUT_NAME)).unwrap_or(false))
            .ok_or("Falta el micrófono virtual (VB-Cable)")?
    };

    let in_cfg = in_dev.default_input_config().map_err(|e| e.to_string())?;
    let out_cfg = out_dev.default_output_config().map_err(|e| e.to_string())?;
    let (in_sr, out_sr) = (in_cfg.sample_rate().0, out_cfg.sample_rate().0);
    let (in_ch, out_ch) = (in_cfg.channels() as usize, out_cfg.channels() as usize);

    let out_q: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::with_capacity(SR as usize)));
    let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(64);

    // ---- hilo de procesamiento ----
    {
        let sh = sh.clone();
        let out_q = out_q.clone();
        std::thread::Builder::new().name("dsp".into()).spawn(move || {
            let mut rnn: Option<Rnn> = None;
            let mut dfn: Option<Dfn> = None;
            let mut rs_in = Resampler::new(in_sr, SR);
            let mut rs_out = Resampler::new(SR, out_sr);
            let mut buf: Vec<f32> = Vec::with_capacity(8192);
            let mut tmp: Vec<f32> = Vec::with_capacity(8192);
            let mut res: Vec<f32> = Vec::with_capacity(8192);
            let mut y = [0f32; FRAME];
            let (mut gain, mut hold) = (1.0f32, 0i32);
            let (mut cpu_avg, mut lvl) = (0f32, -90f32);
            let max_q = out_sr as usize * MAX_LAT_MS / 1000;
            while let Ok(chunk) = rx.recv() {
                tmp.clear();
                rs_in.process(&chunk, &mut tmp);
                buf.extend_from_slice(&tmp);
                while buf.len() >= FRAME {
                    let t0 = Instant::now();
                    let x: Vec<f32> = buf.drain(..FRAME).collect();
                    let on = sh.enabled.load(Relaxed);
                    let mut eng_lat = 0.0;
                    if on {
                        let want = sh.engine.load(Relaxed);
                        if want == 1 && dfn.is_none() {
                            match Dfn::new() {
                                Ok(d) => dfn = Some(d),
                                Err(e) => { sh.set_error(format!("DeepFilterNet: {e}")); sh.engine.store(0, Relaxed); }
                            }
                        }
                        let d: &mut dyn Denoiser = if sh.engine.load(Relaxed) == 1 && dfn.is_some() {
                            sh.engine_active.store(1, Relaxed);
                            dfn.as_mut().unwrap()
                        } else {
                            sh.engine_active.store(0, Relaxed);
                            rnn.get_or_insert_with(Rnn::new)
                        };
                        d.run(&x, &mut y, sh.strength.get());
                        eng_lat = d.latency_ms();
                    } else {
                        y.copy_from_slice(&x);
                    }
                    // nivel (dBFS) tras el filtro
                    let rms = (y.iter().map(|v| v * v).sum::<f32>() / FRAME as f32).sqrt();
                    let db = 20.0 * rms.max(1e-6).log10();
                    lvl = if db > lvl { db } else { lvl * 0.9 + db * 0.1 };
                    // compuerta "Solo mi voz" con retención 300 ms
                    if on && sh.gate_on.load(Relaxed) {
                        if db >= sh.gate_db.get() { hold = 30; } else { hold -= 1; }
                    } else { hold = 30; }
                    let target = if hold > 0 { 1.0 } else { 0.0 };
                    sh.gate_open.store(hold > 0, Relaxed);
                    for v in y.iter_mut() {
                        gain += (target - gain) * if target > gain { 0.02 } else { 0.002 };
                        *v *= gain;
                    }
                    res.clear();
                    rs_out.process(&y, &mut res);
                    let qlen = {
                        let mut q = out_q.lock().unwrap();
                        q.extend(res.iter().copied());
                        if q.len() > max_q { let d = q.len() - max_q / 2; q.drain(..d); }
                        q.len()
                    };
                    let cpu = t0.elapsed().as_secs_f32() / 0.010 * 100.0;
                    cpu_avg = cpu_avg * 0.95 + cpu * 0.05;
                    sh.cpu.set(cpu_avg);
                    sh.level_db.set(lvl);
                    sh.latency_ms.set(qlen as f32 * 1000.0 / out_sr as f32 + eng_lat + 10.0);
                }
            }
        }).map_err(|e| e.to_string())?;
    }

    fn build_in<T>(dev: &cpal::Device, cfg: &cpal::StreamConfig, ch: usize, tx: mpsc::SyncSender<Vec<f32>>, sh: Arc<Shared>)
        -> Result<cpal::Stream, String> where T: SizedSample, f32: FromSample<T> {
        dev.build_input_stream(cfg, move |data: &[T], _| {
            let mono: Vec<f32> = data.chunks(ch)
                .map(|f| f.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / ch as f32).collect();
            let _ = tx.try_send(mono);
        }, move |e| sh.set_error(format!("Micrófono: {e}")), None).map_err(|e| e.to_string())
    }
    fn build_out<T>(dev: &cpal::Device, cfg: &cpal::StreamConfig, ch: usize, q: Arc<Mutex<VecDeque<f32>>>, sh: Arc<Shared>)
        -> Result<cpal::Stream, String> where T: SizedSample + FromSample<f32> {
        dev.build_output_stream(cfg, move |data: &mut [T], _| {
            let mut q = q.lock().unwrap();
            for frame in data.chunks_mut(ch) {
                let v = q.pop_front().unwrap_or(0.0);
                for s in frame.iter_mut() { *s = T::from_sample(v); }
            }
        }, move |e| sh.set_error(format!("Salida: {e}")), None).map_err(|e| e.to_string())
    }

    let icfg: cpal::StreamConfig = in_cfg.clone().into();
    let ocfg: cpal::StreamConfig = out_cfg.clone().into();
    use cpal::SampleFormat as F;
    let ins = match in_cfg.sample_format() {
        F::F32 => build_in::<f32>(&in_dev, &icfg, in_ch, tx, sh.clone()),
        F::I16 => build_in::<i16>(&in_dev, &icfg, in_ch, tx, sh.clone()),
        F::U16 => build_in::<u16>(&in_dev, &icfg, in_ch, tx, sh.clone()),
        F::I32 => build_in::<i32>(&in_dev, &icfg, in_ch, tx, sh.clone()),
        f => Err(format!("Formato de micrófono no soportado: {f:?}")),
    }?;
    let outs = match out_cfg.sample_format() {
        F::F32 => build_out::<f32>(&out_dev, &ocfg, out_ch, out_q, sh.clone()),
        F::I16 => build_out::<i16>(&out_dev, &ocfg, out_ch, out_q, sh.clone()),
        F::U16 => build_out::<u16>(&out_dev, &ocfg, out_ch, out_q, sh.clone()),
        F::I32 => build_out::<i32>(&out_dev, &ocfg, out_ch, out_q, sh.clone()),
        f => Err(format!("Formato de salida no soportado: {f:?}")),
    }?;
    ins.play().map_err(|e| e.to_string())?;
    outs.play().map_err(|e| e.to_string())?;
    sh.set_error("");
    Ok((ins, outs))
}

#[cfg(test)]
mod tests {
    use super::Resampler;
    #[test]
    fn resampler_continuo() {
        for (a, b) in [(44100u32, 48000u32), (48000, 44100), (16000, 48000), (48000, 48000)] {
            let mut r = Resampler::new(a, b);
            let mut out = Vec::new();
            let mut ph = 0f32;
            for _ in 0..1000 {
                let blk: Vec<f32> = (0..441).map(|_| { ph += 0.05; ph.sin() }).collect();
                r.process(&blk, &mut out);
            }
            let exp = 441000.0 * b as f64 / a as f64;
            let jump = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
            assert!((out.len() as f64 - exp).abs() < 3.0, "{a}->{b} len");
            assert!(jump < 0.2, "{a}->{b} salto {jump}");
        }
    }
}
