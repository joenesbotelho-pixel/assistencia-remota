package app.assistencia

import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.os.Process
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.ConcurrentHashMap
import kotlin.concurrent.thread

private const val HEAD = 10 // número, é-chave, é-HEVC, largura e altura; veja `frame` em lib.rs

/** Decodifica o vídeo na placa do aparelho, direto na tela, e mostra sempre o quadro mais novo. */
object Player {
    private data class Shape(val hevc: Boolean, val w: Int, val h: Int)

    /** Tamanho da imagem, para a tela ter a mesma proporção. */
    var size by mutableStateOf(16 to 9); private set

    private val lock = Object()
    private var surface: Surface? = null
    private var running: Running? = null

    fun start() {
        thread(name = "vídeo") {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY)
            while (true) feed(Native.video() ?: break)
        }
    }

    /** A superfície deixa de existir logo depois de `null`: só volta com o decodificador parado. */
    fun show(s: Surface?) {
        synchronized(lock) {
            stop()
            surface = s
        }
        if (s != null) Remote.send("NeedKey")
    }

    private fun stop() {
        running?.stop()
        running = null
    }

    private fun feed(b: ByteArray) {
        val h = ByteBuffer.wrap(b).order(ByteOrder.LITTLE_ENDIAN)
        val number = h.int
        val key = h.get().toInt() != 0
        val shape = Shape(h.get().toInt() != 0, h.short.toInt() and 0xFFFF, h.short.toInt() and 0xFFFF)
        val ok = synchronized(lock) {
            try {
                if (key && running?.shape != shape) {
                    stop()
                    size = shape.w to shape.h
                    running = surface?.let { Running(shape, it) }
                }
                running?.push(number, b) ?: false
            } catch (e: Exception) {
                // Aparelho recusou o formato ou perdeu a superfície: recomeça no próximo quadro-chave.
                Log.w("Assistencia", "vídeo", e)
                stop()
                Remote.send("NeedKey")
                SystemClock.sleep(200)
                false
            }
        }
        Native.took(number)
        if (!ok) Native.done(number, false)
    }

    private class Running(val shape: Shape, surface: Surface) {
        private val codec: MediaCodec
        private val sent = ConcurrentHashMap<Int, Long>()
        @Volatile private var alive = true
        private var late = 0
        private val out: Thread

        init {
            val mime = if (shape.hevc) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC
            codec = MediaCodec.createDecoderByType(mime)
            try {
                val f = MediaFormat.createVideoFormat(mime, shape.w, shape.h)
                f.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, 4 shl 20)
                f.setInteger(MediaFormat.KEY_PRIORITY, 0) // tempo real
                if (Build.VERSION.SDK_INT >= 30) f.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                codec.configure(f, surface, null, 0)
                codec.start()
            } catch (e: Exception) {
                codec.release()
                throw e
            }
            out = thread(name = "tela") {
                Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY)
                try {
                    while (alive) draw()
                } catch (e: IllegalStateException) {
                    if (alive) {
                        Log.w("Assistencia", "tela", e)
                        alive = false
                        Remote.send("NeedKey")
                    }
                }
            }
        }

        fun push(number: Int, b: ByteArray): Boolean {
            check(alive) { "o decodificador parou" }
            val i = codec.dequeueInputBuffer(200_000)
            check(i >= 0) { "o decodificador não aceita quadros" }
            val n = b.size - HEAD
            val to = codec.getInputBuffer(i)!!
            check(n <= to.capacity()) { "quadro grande demais" }
            to.put(b, HEAD, n)
            sent[number] = SystemClock.uptimeMillis()
            codec.queueInputBuffer(i, 0, n, number * 1000L, 0)
            return true
        }

        private val info = MediaCodec.BufferInfo()

        private fun draw() {
            var i = codec.dequeueOutputBuffer(info, 10_000)
            if (i < 0) return
            var number = (info.presentationTimeUs / 1000).toInt()
            while (true) {
                // Já há outro pronto? Este nem vai para a tela.
                val next = codec.dequeueOutputBuffer(info, 0)
                if (next < 0) break
                codec.releaseOutputBuffer(i, false)
                finish(number, false)
                i = next
                number = (info.presentationTimeUs / 1000).toInt()
            }
            codec.releaseOutputBuffer(i, true)
            finish(number, true)
        }

        private fun finish(number: Int, shown: Boolean) {
            Native.done(number, shown)
            val took = sent.remove(number)?.let { SystemClock.uptimeMillis() - it } ?: return
            // Sempre atrasado: este aparelho não dá conta do tamanho da imagem.
            late = if (took > 80) late + 1 else maxOf(0, late - 1)
            if (late > 120) {
                late = 0
                Remote.send("Slow")
            }
        }

        fun stop() {
            alive = false
            out.join(1000)
            codec.release()
        }
    }
}
