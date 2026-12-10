// Motores de supresión de ruido. Trabajan a 48 kHz, tramas de 480 muestras (10 ms), rango [-1, 1].
use nnnoiseless::DenoiseState;

pub const FRAME: usize = 480;

pub trait Denoiser {
    /// Procesa una trama. `strength` 0..1 (0 = sin efecto, 1 = máximo).
    fn run(&mut self, x: &[f32], y: &mut [f32], strength: f32);
    /// Latencia aproximada del motor en ms.
    fn latency_ms(&self) -> f32;
}

// ---------------- RNNoise (ligero) ----------------
pub struct Rnn {
    st: Box<DenoiseState<'static>>,
    dry: Vec<f32>, // señal original retrasada para alinear con la salida
}
impl Rnn {
    pub fn new() -> Self {
        Self { st: DenoiseState::new(), dry: vec![0.0; FRAME * 2] }
    }
}
impl Denoiser for Rnn {
    fn run(&mut self, x: &[f32], y: &mut [f32], strength: f32) {
        let mut inp = [0f32; FRAME];
        let mut out = [0f32; FRAME];
        for (d, s) in inp.iter_mut().zip(x) { *d = s * 32768.0; }
        self.st.process_frame(&mut out, &inp);
        // RNNoise retrasa la salida una trama: alinear la señal seca
        self.dry.copy_within(FRAME.., 0);
        self.dry[FRAME..].copy_from_slice(x);
        let s = strength.clamp(0.0, 1.0);
        for i in 0..FRAME {
            let wet = out[i] / 32768.0;
            y[i] = wet * s + self.dry[i] * (1.0 - s);
        }
    }
    fn latency_ms(&self) -> f32 { 10.0 }
}

// ---------------- DeepFilterNet 3 (calidad) ----------------
pub struct Dfn {
    m: df::tract::DfTract,
    last_lim: f32,
    inb: ndarray::Array2<f32>,
    outb: ndarray::Array2<f32>,
}
impl Dfn {
    pub fn new() -> Result<Self, String> {
        let rp = df::tract::RuntimeParams::default_with_ch(1).with_atten_lim(100.0);
        let m = df::tract::DfTract::new(df::tract::DfParams::default(), &rp).map_err(|e| e.to_string())?;
        if m.hop_size != FRAME || m.sr != 48_000 {
            return Err(format!("Modelo inesperado: hop {} sr {}", m.hop_size, m.sr));
        }
        Ok(Self { m, last_lim: 100.0, inb: ndarray::Array2::zeros((1, FRAME)), outb: ndarray::Array2::zeros((1, FRAME)) })
    }
}
impl Denoiser for Dfn {
    fn run(&mut self, x: &[f32], y: &mut [f32], strength: f32) {
        // intensidad -> límite de atenuación en dB (100 = sin límite)
        let s = strength.clamp(0.0, 1.0);
        let lim = if s >= 0.99 { 100.0 } else { 3.0 + s * 47.0 };
        if (lim - self.last_lim).abs() > 0.5 { self.m.set_atten_lim(lim); self.last_lim = lim; }
        self.inb.row_mut(0).as_slice_mut().unwrap().copy_from_slice(x);
        match self.m.process(self.inb.view(), self.outb.view_mut()) {
            Ok(_) => y.copy_from_slice(self.outb.row(0).as_slice().unwrap()),
            Err(_) => y.copy_from_slice(x),
        }
    }
    fn latency_ms(&self) -> f32 { 30.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn noise(seed: &mut u32) -> f32 {
        *seed ^= *seed << 13; *seed ^= *seed >> 17; *seed ^= *seed << 5;
        (*seed as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    fn bench(name: &str, d: &mut dyn Denoiser) {
        let mut seed = 1234u32;
        let n = 500; // 5 s
        let (mut ein, mut eout) = (0f64, 0f64);
        let t = Instant::now();
        let mut y = [0f32; FRAME];
        for _ in 0..n {
            let x: Vec<f32> = (0..FRAME).map(|_| noise(&mut seed) * 0.1).collect();
            d.run(&x, &mut y, 1.0);
            ein += x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
            eout += y.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        }
        let el = t.elapsed().as_secs_f64();
        let red = 10.0 * (ein / eout.max(1e-12)).log10();
        println!("{name}: ruido reducido {red:.1} dB | CPU {:.1}% de un núcleo | {:.3} ms/trama",
                 el / (n as f64 * 0.01) * 100.0, el * 1000.0 / n as f64);
        assert!(red > 1.0);
    }

    #[test]
    fn rnnoise_reduce_ruido() { bench("RNNoise", &mut Rnn::new()); }

    // "Voz" sintética: armónicos de 140 Hz modulados en sílabas de 4 Hz + ruido. Mide SNR antes/después.
    fn snr_test(name: &str, d: &mut dyn Denoiser, lat_frames: usize) -> f64 {
        let mut seed = 77u32;
        let n = 600;
        let mut clean = Vec::new(); let mut outv = Vec::new();
        let mut y = [0f32; FRAME];
        let mut t = 0f32;
        let mut lp = 0f32;
        for _ in 0..n {
            let mut x = [0f32; FRAME];
            for i in 0..FRAME {
                t += 1.0 / 48000.0;
                let env = (0.5 - 0.5 * (2.0 * std::f32::consts::PI * 4.0 * t).cos()).powi(2);
                let mut v = 0.0;
                for h in 1..25 { let f = 140.0 * h as f32; let a = (-((f - 700.0) / 600.0).powi(2)).exp() + 0.5 * (-((f - 1800.0) / 500.0).powi(2)).exp(); v += a * (2.0 * std::f32::consts::PI * f * t).sin(); }
                let c = 0.08 * env * v;
                lp = lp * 0.9 + noise(&mut seed) * 0.1; // ruido grave tipo ventilador
                clean.push(c);
                x[i] = c + lp * 0.15 + noise(&mut seed) * 0.01;
            }
            d.run(&x, &mut y, 1.0);
            outv.extend_from_slice(&y);
        }
        // buscar mejor alineación y calcular SNR de salida en la segunda mitad
        let start = clean.len() / 2;
        let mut best = (-1e9f64, 0usize);
        for lag in (0..(lat_frames + 2) * FRAME).step_by(8) {
            let (mut sc, mut cc, mut oo) = (0f64, 0f64, 0f64);
            for i in start..clean.len() - lag { let c = clean[i] as f64; let o = outv[i + lag] as f64; sc += c * o; cc += c * c; oo += o * o; }
            let g = sc / cc; let err = oo - 2.0 * g * sc + g * g * cc;
            let snr = 10.0 * (g * g * cc / err.max(1e-12)).log10();
            if snr > best.0 { best = (snr, lag); }
        }
        let (mut cc, mut nn) = (0f64, 0f64);
        let mut seed2 = 77u32; let _ = &mut seed2;
        for i in start..clean.len() { cc += (clean[i] as f64).powi(2); }
        // SNR de entrada aproximada
        let _ = nn; nn = 0.0;
        println!("{name}: SNR salida {:.1} dB (retardo {:.1} ms)", best.0, best.1 as f64 / 48.0);
        best.0
    }

    #[test]
    fn voz_rnnoise() { assert!(snr_test("RNNoise", &mut Rnn::new(), 2) > 3.0); }
    #[test]
    fn voz_dfn() { assert!(snr_test("DeepFilterNet3", &mut Dfn::new().unwrap(), 6) > 3.0); }
    #[test]
    fn voz_sin_filtro() {
        struct Pass; impl Denoiser for Pass { fn run(&mut self, x:&[f32], y:&mut [f32], _:f32){ y.copy_from_slice(x) } fn latency_ms(&self)->f32{0.0} }
        snr_test("Sin filtro", &mut Pass, 0);
    }

    #[test]
    fn dfn_reduce_ruido() { bench("DeepFilterNet3", &mut Dfn::new().unwrap()); }

    #[test]
    fn rnnoise_retardo_una_trama() {
        // Con intensidad 0 la salida debe ser la entrada retrasada 1 trama
        let mut r = Rnn::new();
        let mut seed = 9u32;
        let a: Vec<f32> = (0..FRAME).map(|_| noise(&mut seed) * 0.3).collect();
        let b: Vec<f32> = (0..FRAME).map(|_| noise(&mut seed) * 0.3).collect();
        let mut y = [0f32; FRAME];
        r.run(&a, &mut y, 0.0);
        r.run(&b, &mut y, 0.0);
        assert!(y.iter().zip(&a).all(|(p, q)| (p - q).abs() < 1e-6));
    }
}

#[cfg(test)]
mod voz_real {
    use super::*;
    fn load(p: &str) -> Vec<f32> {
        std::fs::read(p).map(|b| b.chunks(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()).unwrap_or_default()
    }
    fn run(name: &str, d: &mut dyn Denoiser, tag: &str) {
        let x = load("/tmp/mix.f32");
        if x.is_empty() { return; }
        let mut out = Vec::with_capacity(x.len());
        let mut y = [0f32; FRAME];
        for f in x.chunks_exact(FRAME) { d.run(f, &mut y, 1.0); out.extend_from_slice(&y); }
        let b: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(format!("/tmp/out_{tag}.f32"), b).unwrap();
        println!("{name}: procesado");
    }
    #[test] fn real_rnn() { run("RNNoise", &mut Rnn::new(), "rnn"); }
    #[test] fn real_dfn() { run("DFN", &mut Dfn::new().unwrap(), "dfn"); }
}
