// Núcleo de VozLimpia para Android. Reutiliza los motores de la app de PC.
#[path = "../../../src-tauri/src/engine.rs"]
#[allow(dead_code)]
mod engine;

use engine::{Denoiser, Dfn, Rnn, FRAME};
use jni::objects::{JClass, JFloatArray};
use jni::sys::{jboolean, jfloat, jfloatArray, jint};
use jni::JNIEnv;

/// Procesa un audio completo mono a 48 kHz.
/// engine: 0 = RNNoise, 1 = DeepFilterNet. strength 0..1. gate_db <= -100 = sin compuerta.
pub fn process(x: &[f32], engine: i32, strength: f32, gate_db: f32, normalize: bool) -> Vec<f32> {
    let mut d: Box<dyn Denoiser> = if engine == 1 {
        match Dfn::new() { Ok(d) => Box::new(d), Err(_) => Box::new(Rnn::new()) }
    } else { Box::new(Rnn::new()) };

    // Compensar el retardo del motor para que la salida quede alineada
    let lat = (d.latency_ms() * 48.0) as usize;
    let total = (x.len() + lat).div_ceil(FRAME) * FRAME;
    let mut y = Vec::with_capacity(total);
    let mut fin = [0f32; FRAME];
    let mut fout = [0f32; FRAME];
    for i in (0..total).step_by(FRAME) {
        for k in 0..FRAME { fin[k] = *x.get(i + k).unwrap_or(&0.0); }
        d.run(&fin, &mut fout, strength);
        y.extend_from_slice(&fout);
    }
    let mut y: Vec<f32> = y[lat..lat + x.len()].to_vec();

    // Compuerta "Solo mi voz": silencia tramos por debajo del umbral (retención 300 ms)
    if gate_db > -100.0 {
        let (mut gain, mut hold) = (1.0f32, 30i32);
        for chunk in y.chunks_mut(FRAME) {
            let rms = (chunk.iter().map(|v| v * v).sum::<f32>() / chunk.len() as f32).sqrt();
            let db = 20.0 * rms.max(1e-6).log10();
            if db >= gate_db { hold = 30; } else { hold -= 1; }
            let target = if hold > 0 { 1.0 } else { 0.0 };
            for v in chunk.iter_mut() {
                gain += (target - gain) * if target > gain { 0.02 } else { 0.002 };
                *v *= gain;
            }
        }
    }

    // Normalizar volumen: pico a -1 dBFS, ganancia máxima +20 dB
    if normalize {
        let peak = y.iter().fold(0f32, |m, v| m.max(v.abs()));
        if peak > 1e-4 {
            let g = (0.89 / peak).min(10.0);
            for v in y.iter_mut() { *v *= g; }
        }
    }
    y
}

#[no_mangle]
pub extern "system" fn Java_com_vozlimpia_app_Native_denoise<'l>(
    mut env: JNIEnv<'l>, _cls: JClass<'l>, input: JFloatArray<'l>,
    engine: jint, strength: jfloat, gate_db: jfloat, normalize: jboolean,
) -> jfloatArray {
    let n = env.get_array_length(&input).unwrap_or(0) as usize;
    let mut x = vec![0f32; n];
    if env.get_float_array_region(&input, 0, &mut x).is_err() { return std::ptr::null_mut(); }
    let y = process(&x, engine, strength, gate_db, normalize != 0);
    match env.new_float_array(y.len() as i32) {
        Ok(out) => {
            if env.set_float_array_region(&out, 0, &y).is_err() { return std::ptr::null_mut(); }
            out.into_raw()
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::process;
    fn load(p: &str) -> Vec<f32> {
        std::fs::read(p).map(|b| b.chunks(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()).unwrap_or_default()
    }
    // Alineación correcta = la mejor correlación con la voz limpia está en desplazamiento 0
    #[test]
    fn alineado_y_limpio() {
        let (c, m) = (load("/tmp/clean.f32"), load("/tmp/mix.f32"));
        if c.is_empty() { return; }
        for eng in [0, 1] {
            let y = process(&m, eng, 1.0, -200.0, false);
            assert_eq!(y.len(), m.len());
            let snr = |lag: usize| {
                let n = c.len() - lag;
                let (mut sc, mut cc, mut oo) = (0f64, 0f64, 0f64);
                for i in 0..n { let a = c[i] as f64; let b = y[i + lag] as f64; sc += a * b; cc += a * a; oo += b * b; }
                let g = sc / cc; 10.0 * (g * g * cc / (oo - 2.0 * g * sc + g * g * cc)).log10()
            };
            let best = (0..2400).step_by(48).max_by(|a, b| snr(*a).partial_cmp(&snr(*b)).unwrap()).unwrap();
            println!("motor {eng}: SNR {:.1} dB, mejor desplazamiento {} ms", snr(0), best / 48);
            assert!(best <= 48, "desalineado {best}");
        }
    }
}
