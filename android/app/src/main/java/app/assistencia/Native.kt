package app.assistencia

import android.content.Context

/** Rede e som em Rust; veja `android/native/src/lib.rs`. */
object Native {
    init { System.loadLibrary("assistencia_android") }

    @JvmStatic external fun start(context: Context)
    @JvmStatic external fun valid(link: String): Boolean
    @JvmStatic external fun join(epoch: Long, link: String, name: String, hevc: Boolean, w: Int, h: Int)
    @JvmStatic external fun leave()
    @JvmStatic external fun send(m: String)
    @JvmStatic external fun pad(id: Int, buttons: Int, lt: Int, rt: Int, lx: Int, ly: Int, rx: Int, ry: Int)
    @JvmStatic external fun took(number: Int)
    @JvmStatic external fun done(number: Int, shown: Boolean)
    @JvmStatic external fun event(): String?
    @JvmStatic external fun video(): ByteArray?
    @JvmStatic external fun pointer(): ByteArray?
    @JvmStatic external fun play(out: FloatArray)
}
