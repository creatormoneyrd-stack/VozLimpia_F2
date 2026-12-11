package com.vozlimpia.app

/** Puente al motor en Rust (libvozlimpia_core.so). Audio mono 48 kHz en rango [-1, 1]. */
object Native {
    init { System.loadLibrary("vozlimpia_core") }

    /** engine: 0 = Ligero (RNNoise), 1 = Calidad (DeepFilterNet). gateDb <= -100 desactiva la compuerta. */
    @JvmStatic external fun denoise(input: FloatArray, engine: Int, strength: Float, gateDb: Float, normalize: Boolean): FloatArray?
}
