package com.vozlimpia.app

import android.Manifest
import android.app.Activity
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.view.View
import android.view.WindowManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.RadioGroup
import android.widget.SeekBar
import android.widget.Switch
import android.widget.TextView
import android.widget.Toast
import androidx.core.content.FileProvider
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.log10
import kotlin.math.max
import kotlin.math.sqrt

class MainActivity : Activity() {

    private val ui = Handler(Looper.getMainLooper())
    private val prefs by lazy { getSharedPreferences("cfg", MODE_PRIVATE) }

    private lateinit var btnRec: Button
    private lateinit var level: ProgressBar
    private lateinit var status: TextView
    private lateinit var result: LinearLayout
    private lateinit var strengthLbl: TextView

    @Volatile private var recording = false
    @Volatile private var playing = false
    private var raw: FloatArray? = null      // audio original 48 kHz
    private var clean: FloatArray? = null    // audio limpio
    private var sharedFile: File? = null
    private var procGen = 0                  // descarta procesados viejos

    private var engine: Int
        get() = prefs.getInt("engine", 1)
        set(v) { prefs.edit().putInt("engine", v).apply() }
    private var strength: Int
        get() = prefs.getInt("strength", 100)
        set(v) { prefs.edit().putInt("strength", v).apply() }
    private var gate: Boolean
        get() = prefs.getBoolean("gate", false)
        set(v) { prefs.edit().putBoolean("gate", v).apply() }
    private var normalize: Boolean
        get() = prefs.getBoolean("norm", true)
        set(v) { prefs.edit().putBoolean("norm", v).apply() }

    override fun onCreate(b: Bundle?) {
        super.onCreate(b)
        setContentView(R.layout.main)
        btnRec = findViewById(R.id.btnRec)
        level = findViewById(R.id.level)
        status = findViewById(R.id.status)
        result = findViewById(R.id.result)
        strengthLbl = findViewById(R.id.strengthLbl)

        // ---- ajustes ----
        val eg = findViewById<RadioGroup>(R.id.engine)
        eg.check(if (engine == 1) R.id.engHq else R.id.engLight)
        eg.setOnCheckedChangeListener { _, id -> engine = if (id == R.id.engHq) 1 else 0; reprocess() }

        val sb = findViewById<SeekBar>(R.id.strength)
        sb.progress = strength
        strengthLbl.text = "INTENSIDAD ${strength}%"
        sb.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(s: SeekBar, p: Int, u: Boolean) { strengthLbl.text = "INTENSIDAD $p%" }
            override fun onStartTrackingTouch(s: SeekBar) {}
            override fun onStopTrackingTouch(s: SeekBar) { strength = s.progress; reprocess() }
        })
        findViewById<Switch>(R.id.gate).apply { isChecked = gate; setOnCheckedChangeListener { _, c -> gate = c; reprocess() } }
        findViewById<Switch>(R.id.normalize).apply { isChecked = normalize; setOnCheckedChangeListener { _, c -> normalize = c; reprocess() } }

        // ---- acciones ----
        btnRec.setOnClickListener { if (recording) stopRec() else startRec() }
        findViewById<Button>(R.id.btnOpen).setOnClickListener {
            @Suppress("DEPRECATION")
            startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE); type = "audio/*"
            }, REQ_OPEN)
        }
        findViewById<Button>(R.id.btnPlayClean).setOnClickListener { clean?.let { play(it) } }
        findViewById<Button>(R.id.btnPlayOrig).setOnClickListener { raw?.let { play(it) } }
        findViewById<Button>(R.id.btnWhatsapp).setOnClickListener { share("com.whatsapp") }
        findViewById<Button>(R.id.btnShare).setOnClickListener { share(null) }
        findViewById<Button>(R.id.btnSave).setOnClickListener { save() }

        handleIntent(intent)
    }

    override fun onNewIntent(i: Intent) { super.onNewIntent(i); handleIntent(i) }

    /** Audio compartido desde WhatsApp u otra app. */
    private fun handleIntent(i: Intent?) {
        if (i == null || i.action != Intent.ACTION_SEND) return
        @Suppress("DEPRECATION")
        val uri: Uri? = if (Build.VERSION.SDK_INT >= 33) i.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                        else i.getParcelableExtra(Intent.EXTRA_STREAM)
        uri?.let { loadUri(it) }
    }

    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override fun onActivityResult(req: Int, res: Int, data: Intent?) {
        super.onActivityResult(req, res, data)
        if (req == REQ_OPEN && res == RESULT_OK) data?.data?.let { loadUri(it) }
    }

    private fun loadUri(uri: Uri) {
        stopPlay()
        setStatus("Leyendo audio…")
        Thread {
            try {
                val pcm = AudioIO.decode(this, uri)
                if (pcm.size < SR / 4) throw IllegalStateException("Audio demasiado corto")
                ui.post { raw = pcm; reprocess() }
            } catch (e: Exception) {
                ui.post { setStatus("No se pudo leer el audio: ${e.message}") }
            }
        }.start()
    }

    // ---------------- grabación ----------------
    private fun startRec() {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQ_MIC); return
        }
        stopPlay()
        val min = AudioRecord.getMinBufferSize(SR, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_FLOAT)
        val rec = try {
            AudioRecord(MediaRecorder.AudioSource.MIC, SR, AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_FLOAT, max(min, SR / 5 * 4))
        } catch (e: Exception) { setStatus("Micrófono no disponible"); return }
        if (rec.state != AudioRecord.STATE_INITIALIZED) { rec.release(); setStatus("Micrófono ocupado por otra app"); return }

        recording = true
        btnRec.isSelected = true
        btnRec.text = "DETENER"
        result.visibility = View.GONE
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        val t0 = System.currentTimeMillis()
        Thread {
            val buf = FloatArray(SR / 50) // 20 ms
            val all = FloatList()
            rec.startRecording()
            var tick = 0
            while (recording) {
                val n = rec.read(buf, 0, buf.size, AudioRecord.READ_BLOCKING)
                if (n <= 0) continue
                all.addAll(buf, n)
                if (++tick % 3 == 0) {
                    var e = 0f; for (k in 0 until n) e += buf[k] * buf[k]
                    val db = 20 * log10(max(sqrt(e / n), 1e-5f))
                    val secs = (System.currentTimeMillis() - t0) / 1000
                    ui.post {
                        level.progress = ((db + 60) / 60 * 100).toInt().coerceIn(0, 100)
                        status.text = "Grabando… %d:%02d".format(secs / 60, secs % 60)
                    }
                }
            }
            rec.stop(); rec.release()
            val pcm = all.toArray()
            ui.post {
                level.progress = 0
                if (pcm.size < SR / 4) setStatus("Grabación demasiado corta") else { raw = pcm; reprocess() }
            }
        }.start()
    }

    private fun stopRec() {
        recording = false
        btnRec.isSelected = false
        btnRec.text = "GRABAR"
        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        setStatus("Procesando…")
    }

    override fun onRequestPermissionsResult(req: Int, p: Array<out String>, r: IntArray) {
        super.onRequestPermissionsResult(req, p, r)
        if (req == REQ_MIC) {
            if (r.firstOrNull() == PackageManager.PERMISSION_GRANTED) startRec()
            else setStatus("Sin permiso de micrófono no se puede grabar")
        }
    }

    // ---------------- procesado ----------------
    private fun reprocess() {
        val src = raw ?: return
        val gen = ++procGen
        val eng = engine; val st = strength / 100f; val gt = if (gate) -45f else -200f; val nm = normalize
        setStatus("Limpiando ruido…")
        Thread {
            val t = System.currentTimeMillis()
            val out = try { Native.denoise(src, eng, st, gt, nm) } catch (e: Throwable) { null }
            val ms = System.currentTimeMillis() - t
            ui.post {
                if (gen != procGen) return@post
                if (out == null) { setStatus("Error al procesar el audio"); return@post }
                clean = out
                sharedFile = null
                result.visibility = View.VISIBLE
                val secs = src.size / SR
                setStatus("Listo: %d:%02d de audio en %.1f s · %s".format(secs / 60, secs % 60, ms / 1000f,
                    if (eng == 1) "Calidad" else "Ligero"))
            }
        }.start()
    }

    // ---------------- reproducción ----------------
    private fun play(data: FloatArray) {
        stopPlay()
        playing = true
        Thread {
            val min = AudioTrack.getMinBufferSize(SR, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_FLOAT)
            val tr = AudioTrack.Builder()
                .setAudioAttributes(AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .setAudioFormat(AudioFormat.Builder()
                    .setEncoding(AudioFormat.ENCODING_PCM_FLOAT)
                    .setSampleRate(SR)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build())
                .setBufferSizeInBytes(max(min, SR * 4 / 5))
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()
            tr.play()
            var p = 0
            while (p < data.size && playing) {
                val n = minOf(SR / 10, data.size - p)
                tr.write(data, p, n, AudioTrack.WRITE_BLOCKING)
                p += n
            }
            if (playing) Thread.sleep(300)
            tr.stop(); tr.release()
            playing = false
        }.start()
    }

    private fun stopPlay() { playing = false }

    // ---------------- exportar ----------------
    private fun exportFile(): File? {
        sharedFile?.let { if (it.exists()) return it }
        val pcm = clean ?: return null
        val dir = File(cacheDir, "shared").apply { mkdirs(); listFiles()?.forEach { it.delete() } }
        val name = "VozLimpia_" + SimpleDateFormat("yyyyMMdd_HHmmss", Locale.US).format(Date())
        val f = try {
            File(dir, "$name.m4a").also { AudioIO.encodeM4a(pcm, it) }
        } catch (e: Exception) {
            File(dir, "$name.wav").also { AudioIO.writeWav(pcm, it) }
        }
        sharedFile = f
        return f
    }

    private fun share(pkg: String?) {
        setStatus("Preparando audio…")
        Thread {
            val f = exportFile()
            ui.post {
                if (f == null) { setStatus("No hay audio"); return@post }
                val uri = FileProvider.getUriForFile(this, "$packageName.files", f)
                val send = Intent(Intent.ACTION_SEND).apply {
                    type = if (f.name.endsWith(".m4a")) "audio/mp4" else "audio/wav"
                    putExtra(Intent.EXTRA_STREAM, uri)
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
                setStatus("Listo para enviar")
                if (pkg != null) {
                    try { startActivity(Intent(send).setPackage(pkg)); return@post }
                    catch (e: Exception) {
                        try { startActivity(Intent(send).setPackage("com.whatsapp.w4b")); return@post } // WhatsApp Business
                        catch (e2: Exception) { toast("WhatsApp no está instalado") }
                    }
                }
                startActivity(Intent.createChooser(send, "Enviar audio limpio"))
            }
        }.start()
    }

    private fun save() {
        Thread {
            val f = exportFile()
            val msg = try {
                if (f == null) "No hay audio"
                else if (Build.VERSION.SDK_INT >= 29) {
                    val cv = ContentValues().apply {
                        put(MediaStore.Audio.Media.DISPLAY_NAME, f.name)
                        put(MediaStore.Audio.Media.MIME_TYPE, if (f.name.endsWith(".m4a")) "audio/mp4" else "audio/wav")
                        put(MediaStore.Audio.Media.RELATIVE_PATH, "Music/VozLimpia")
                    }
                    val uri = contentResolver.insert(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, cv)!!
                    contentResolver.openOutputStream(uri)!!.use { o -> f.inputStream().use { it.copyTo(o) } }
                    "Guardado en Música/VozLimpia"
                } else {
                    val d = File(getExternalFilesDir(null), "VozLimpia").apply { mkdirs() }
                    f.copyTo(File(d, f.name), overwrite = true)
                    "Guardado en ${d.path}"
                }
            } catch (e: Exception) { "No se pudo guardar: ${e.message}" }
            ui.post { toast(msg) }
        }.start()
    }

    private fun setStatus(s: String) { status.text = s }
    private fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_LONG).show()

    override fun onDestroy() { recording = false; playing = false; super.onDestroy() }

    companion object {
        private const val REQ_MIC = 1
        private const val REQ_OPEN = 2
    }
}
