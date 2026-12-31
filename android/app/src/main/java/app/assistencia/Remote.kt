package app.assistencia

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.media.MediaCodecList
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.WindowManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import org.json.JSONArray
import org.json.JSONObject
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread

class Pointer(val image: ImageBitmap, val hot: Offset)

/** O estado do app: a sessão com o outro computador e o que se manda para ele. */
object Remote {
    enum class Phase { Home, Searching, Asking, On }

    var phase by mutableStateOf(Phase.Home); private set
    var problem by mutableStateOf("")
    var link by mutableStateOf("")
    var name by mutableStateOf("")
    var who by mutableStateOf(""); private set
    /** O PC aceita controle? Nulo se a versão dele não conhece isso. */
    var pads by mutableStateOf<Boolean?>(null); private set
    var info by mutableStateOf(""); private set
    var pointer by mutableStateOf<Pointer?>(null); private set
    /** Um jogo escondeu o ponteiro: o dedo passa a mover a "mira". */
    var game by mutableStateOf(false); private set
    /** O ponteiro daqui e o da pessoa de lá, de 0 a 1. */
    var at by mutableStateOf(Offset(0.5f, 0.5f)); private set
    var theirs by mutableStateOf<Offset?>(null); private set

    private lateinit var ctx: Context
    private val ui = Handler(Looper.getMainLooper())
    private var epoch = 0L
    private var sound: Sound? = null
    private var copied: String? = null
    private val clipboard get() = ctx.getSystemService(ClipboardManager::class.java)
    private val prefs get() = ctx.getSharedPreferences("app", Context.MODE_PRIVATE)

    fun init(c: Context) {
        if (::ctx.isInitialized) return
        ctx = c.applicationContext
        Native.start(ctx)
        name = prefs.getString("nome", null) ?: Build.MODEL
        Pads.init(ctx)
        Player.start()
        thread(name = "avisos") {
            while (true) {
                val e = JSONObject(Native.event() ?: break)
                ui.post { if (e.getLong("epoch") == epoch) on(e.getString("kind"), e.get("v")) }
            }
        }
        clipboard.addPrimaryClipChangedListener {
            if (phase != Phase.On) return@addPrimaryClipChangedListener
            val clip = clipboard.primaryClip ?: return@addPrimaryClipChangedListener
            // O que um gerenciador de senhas copia fica só no celular.
            if (Build.VERSION.SDK_INT >= 33 && clip.description.extras?.getBoolean(android.content.ClipDescription.EXTRA_IS_SENSITIVE) == true) return@addPrimaryClipChangedListener
            val t = clip.getItemAt(0)?.text?.toString() ?: return@addPrimaryClipChangedListener
            if (t != copied && t.length <= 300_000) {
                copied = t
                send("Clip", t)
            }
        }
    }

    fun connect() {
        val l = link.trim()
        if (!Native.valid(l)) {
            problem = "Esse link não é válido. Copie-o inteiro, começando por “assistencia:”."
            return
        }
        problem = ""
        prefs.edit().putString("nome", name.trim()).apply()
        phase = Phase.Searching
        val wm = ctx.getSystemService(WindowManager::class.java)
        val (w, h) = if (Build.VERSION.SDK_INT >= 30) wm.maximumWindowMetrics.bounds.let { it.width() to it.height() } else ctx.resources.displayMetrics.let { it.widthPixels to it.heightPixels }
        // A tela remota aparece deitada.
        Native.join(++epoch, l, name.trim().ifEmpty { "Celular" }, hevc, maxOf(w, h), minOf(w, h))
    }

    private val hevc by lazy {
        MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.any { c ->
            !c.isEncoder && c.supportedTypes.any { it.equals("video/hevc", true) } && (Build.VERSION.SDK_INT < 29 || c.isHardwareAccelerated)
        }
    }

    fun leave(why: String = "") {
        epoch++
        Native.leave()
        sound?.stop()
        sound = null
        Pads.forget()
        phase = Phase.Home
        problem = why
        info = ""
        pointer = null
        theirs = null
        game = false
        at = Offset(0.5f, 0.5f)
    }

    private fun on(kind: String, v: Any) {
        when (kind) {
            "asking" -> phase = Phase.Asking
            "on" -> {
                v as JSONObject
                who = v.getString("who")
                pads = if (v.isNull("pads")) null else v.getBoolean("pads")
                phase = Phase.On
                sound = Sound(ctx).also { it.start() }
                Pads.announce()
            }
            "end" -> leave(v as String)
            "info" -> info = v as String
            "visible" -> game = !(v as Boolean)
            "at" -> theirs = (v as JSONArray).let { Offset(it.getDouble(0).toFloat(), it.getDouble(1).toFloat()) }
            "clip" -> {
                copied = v as String
                clipboard.setPrimaryClip(ClipData.newPlainText("Assistência Remota", v))
            }
            "rumble" -> (v as JSONArray).let { Pads.rumble(it.getInt(0), it.getInt(1), it.getInt(2)) }
            "pointer" -> Native.pointer()?.let { b ->
                val d = ByteBuffer.wrap(b).order(ByteOrder.LITTLE_ENDIAN)
                val (w, h, x, y) = List(4) { d.int }
                val image = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).apply { copyPixelsFromBuffer(d.slice()) }
                pointer = Pointer(image.asImageBitmap(), Offset(x.toFloat(), y.toFloat()))
            }
        }
    }

    // ---- o que se manda; os nomes são os de `ToHost`, em `proto.rs` ----

    fun send(what: String, vararg v: Any) {
        if (phase != Phase.On) return
        Native.send(if (v.isEmpty()) JSONObject.quote(what) else JSONObject().put(what, if (v.size == 1) v[0] else JSONArray(v)).toString())
    }

    fun move(to: Offset) {
        at = Offset(to.x.coerceIn(0f, 1f), to.y.coerceIn(0f, 1f))
        theirs = null
        send("Move", at.x.toDouble(), at.y.toDouble())
    }

    fun slide(dx: Float, dy: Float) = send("Slide", Math.round(dx), Math.round(dy))

    fun button(b: Int, down: Boolean) {
        // A pessoa de lá pode ter mexido o ponteiro: o clique tem de cair onde o daqui está.
        if (!game) move(at)
        send("Button", b, down)
    }

    fun click(b: Int) {
        button(b, true)
        button(b, false)
    }

    fun wheel(v: Int, h: Int = 0) = send("Wheel", v, h)

    fun key(scan: Int, extended: Boolean, down: Boolean) = send("Key", scan, extended, down)

    fun tap(scan: Int, extended: Boolean = false) {
        key(scan, extended, true)
        key(scan, extended, false)
    }

    /** O app saiu da frente: nada pode ficar apertado do outro lado. */
    fun paused() {
        send("ReleaseAll")
        Pads.forget()
    }
}
