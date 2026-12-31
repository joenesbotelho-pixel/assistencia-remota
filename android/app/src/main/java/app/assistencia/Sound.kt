package app.assistencia

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Process
import android.util.Log
import kotlin.concurrent.thread

private const val RATE = 48_000
private const val BLOCK = RATE / 100 // 10 ms

/** Toca o som do outro computador. */
class Sound(ctx: Context) {
    private val am = ctx.getSystemService(AudioManager::class.java)
    private val attrs = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_GAME).setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build()
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN).setAudioAttributes(attrs).setOnAudioFocusChangeListener {}.build()
    @Volatile private var alive = true

    fun start() {
        am.requestAudioFocus(focus)
        thread(name = "som") {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
            try {
                play()
            } catch (e: RuntimeException) {
                Log.e("Assistencia", "som", e)
            }
        }
    }

    fun stop() {
        alive = false
        am.abandonAudioFocusRequest(focus)
    }

    private fun play() {
        val fmt = AudioFormat.Builder().setSampleRate(RATE).setEncoding(AudioFormat.ENCODING_PCM_FLOAT).setChannelMask(AudioFormat.CHANNEL_OUT_STEREO).build()
        val min = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_FLOAT)
        val t = AudioTrack.Builder().setAudioAttributes(attrs).setAudioFormat(fmt).setBufferSizeInBytes(maxOf(min, BLOCK * 4 * 8)).setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY).build()
        val b = FloatArray(BLOCK * 2)
        try {
            t.play()
            while (alive) {
                Native.play(b)
                check(t.write(b, 0, b.size, AudioTrack.WRITE_BLOCKING) >= 0) { "o som parou" }
            }
        } finally {
            t.release()
        }
    }
}
