package com.vozlimpia.app

import android.content.Context
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMuxer
import android.media.AudioFormat
import android.net.Uri
import java.io.File
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder

const val SR = 48000

/** Lista creciente de floats sin boxing. */
class FloatList(cap: Int = SR * 10) {
    var data = FloatArray(cap); private set
    var size = 0; private set
    fun add(v: Float) { if (size == data.size) data = data.copyOf(data.size * 2); data[size++] = v }
    fun addAll(a: FloatArray, n: Int) { for (i in 0 until n) add(a[i]) }
    fun toArray(): FloatArray = data.copyOf(size)
}

object AudioIO {

    /** Remuestreo lineal a 48 kHz. */
    fun resample(x: FloatArray, from: Int, to: Int = SR): FloatArray {
        if (from == to || x.isEmpty()) return x
        val n = (x.size.toLong() * to / from).toInt()
        val out = FloatArray(n)
        val r = from.toDouble() / to
        for (i in 0 until n) {
            val p = i * r
            val j = p.toInt()
            val f = (p - j).toFloat()
            val a = x[minOf(j, x.size - 1)]
            val b = x[minOf(j + 1, x.size - 1)]
            out[i] = a + (b - a) * f
        }
        return out
    }

    /** Decodifica cualquier audio que Android soporte (ogg/opus de WhatsApp, m4a, mp3, wav...) a mono 48 kHz. */
    fun decode(ctx: Context, uri: Uri): FloatArray {
        val ex = MediaExtractor()
        ex.setDataSource(ctx, uri, null)
        var track = -1
        for (i in 0 until ex.trackCount) {
            val mime = ex.getTrackFormat(i).getString(MediaFormat.KEY_MIME) ?: ""
            if (mime.startsWith("audio/")) { track = i; break }
        }
        require(track >= 0) { "El archivo no contiene audio" }
        ex.selectTrack(track)
        val fmt = ex.getTrackFormat(track)
        val codec = MediaCodec.createDecoderByType(fmt.getString(MediaFormat.KEY_MIME)!!)
        codec.configure(fmt, null, null, 0)
        codec.start()

        var sr = fmt.getInteger(MediaFormat.KEY_SAMPLE_RATE)
        var ch = fmt.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
        var isFloat = false
        val out = FloatList()
        val info = MediaCodec.BufferInfo()
        var inEos = false
        var outEos = false
        try {
            while (!outEos) {
                if (!inEos) {
                    val ii = codec.dequeueInputBuffer(10_000)
                    if (ii >= 0) {
                        val buf = codec.getInputBuffer(ii)!!
                        val n = ex.readSampleData(buf, 0)
                        if (n < 0) {
                            codec.queueInputBuffer(ii, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                            inEos = true
                        } else {
                            codec.queueInputBuffer(ii, 0, n, ex.sampleTime, 0)
                            ex.advance()
                        }
                    }
                }
                val oi = codec.dequeueOutputBuffer(info, 10_000)
                if (oi == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                    val f = codec.outputFormat
                    sr = f.getInteger(MediaFormat.KEY_SAMPLE_RATE)
                    ch = f.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
                    isFloat = f.containsKey(MediaFormat.KEY_PCM_ENCODING) &&
                        f.getInteger(MediaFormat.KEY_PCM_ENCODING) == AudioFormat.ENCODING_PCM_FLOAT
                } else if (oi >= 0) {
                    val b = codec.getOutputBuffer(oi)!!
                    b.position(info.offset); b.limit(info.offset + info.size)
                    b.order(ByteOrder.nativeOrder())
                    if (isFloat) {
                        val fb = b.asFloatBuffer()
                        val frames = fb.remaining() / ch
                        for (k in 0 until frames) { var s = 0f; for (c in 0 until ch) s += fb.get(); out.add(s / ch) }
                    } else {
                        val sb = b.asShortBuffer()
                        val frames = sb.remaining() / ch
                        for (k in 0 until frames) { var s = 0f; for (c in 0 until ch) s += sb.get() / 32768f; out.add(s / ch) }
                    }
                    codec.releaseOutputBuffer(oi, false)
                    if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) outEos = true
                }
            }
        } finally {
            codec.stop(); codec.release(); ex.release()
        }
        return resample(out.toArray(), sr)
    }

    private fun ptsUs(sample: Int): Long = sample.toLong() * 1_000_000L / SR

    /** Codifica mono 48 kHz a AAC (.m4a), formato que WhatsApp envía como audio. */
    fun encodeM4a(pcm: FloatArray, file: File) {
        val fmt = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_AAC, SR, 1)
        fmt.setInteger(MediaFormat.KEY_AAC_PROFILE, MediaCodecInfo.CodecProfileLevel.AACObjectLC)
        fmt.setInteger(MediaFormat.KEY_BIT_RATE, 96_000)
        fmt.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, 16_384)
        val enc = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_AAC)
        enc.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        enc.start()
        val mux = MediaMuxer(file.path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
        var track = -1
        var started = false
        val info = MediaCodec.BufferInfo()
        var pos = 0
        var inEos = false
        var outEos = false
        try {
            while (!outEos) {
                if (!inEos) {
                    val ii = enc.dequeueInputBuffer(10_000)
                    if (ii >= 0) {
                        val b = enc.getInputBuffer(ii)!!
                        b.clear(); b.order(ByteOrder.nativeOrder())
                        val n = minOf(b.capacity() / 2, pcm.size - pos)
                        if (n <= 0) {
                            enc.queueInputBuffer(ii, 0, 0, ptsUs(pos), MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                            inEos = true
                        } else {
                            for (k in 0 until n) b.putShort((pcm[pos + k].coerceIn(-1f, 1f) * 32767f).toInt().toShort())
                            enc.queueInputBuffer(ii, 0, n * 2, ptsUs(pos), 0)
                            pos += n
                        }
                    }
                }
                val oi = enc.dequeueOutputBuffer(info, 10_000)
                if (oi == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                    track = mux.addTrack(enc.outputFormat)
                    mux.start(); started = true
                } else if (oi >= 0) {
                    val b = enc.getOutputBuffer(oi)!!
                    if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) info.size = 0
                    if (info.size > 0 && started) {
                        b.position(info.offset); b.limit(info.offset + info.size)
                        mux.writeSampleData(track, b, info)
                    }
                    enc.releaseOutputBuffer(oi, false)
                    if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) outEos = true
                }
            }
        } finally {
            enc.stop(); enc.release()
            if (started) mux.stop()
            mux.release()
        }
    }

    /** Respaldo: WAV 16 bits mono 48 kHz. */
    fun writeWav(pcm: FloatArray, file: File) {
        val data = pcm.size * 2
        val bb = ByteBuffer.allocate(44 + data).order(ByteOrder.LITTLE_ENDIAN)
        bb.put("RIFF".toByteArray()); bb.putInt(36 + data); bb.put("WAVE".toByteArray())
        bb.put("fmt ".toByteArray()); bb.putInt(16); bb.putShort(1); bb.putShort(1)
        bb.putInt(SR); bb.putInt(SR * 2); bb.putShort(2); bb.putShort(16)
        bb.put("data".toByteArray()); bb.putInt(data)
        for (v in pcm) bb.putShort((v.coerceIn(-1f, 1f) * 32767f).toInt().toShort())
        FileOutputStream(file).use { it.write(bb.array()) }
    }
}
