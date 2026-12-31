package app.assistencia

import android.content.Context
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** Teclado do celular e teclados ligados a ele, em códigos físicos de PC. */
object Keys {
    /** Ctrl, Alt e Windows tocados na barra valem para a próxima tecla. */
    var held by mutableStateOf(setOf<Pair<Int, Boolean>>()); private set
    val CTRL = 0x1D to false
    val ALT = 0x38 to false
    val WIN = 0x5B to true

    // Códigos do Linux que mudam no PC; de 1 a 88 são os mesmos.
    private val EXTENDED = mapOf(
        96 to 0x1C, 97 to 0x1D, 98 to 0x35, 99 to 0x37, 100 to 0x38, 102 to 0x47, 103 to 0x48, 104 to 0x49, 105 to 0x4B, 106 to 0x4D,
        107 to 0x4F, 108 to 0x50, 109 to 0x51, 110 to 0x52, 111 to 0x53, 125 to 0x5B, 126 to 0x5C, 127 to 0x5D,
    )
    private const val ROWS = "1234567890\u0000\u0000\u0000\u0000qwertyuiop\u0000\u0000\u0000\u0000asdfghjkl\u0000\u0000\u0000\u0000\u0000zxcvbnm"

    fun hold(k: Pair<Int, Boolean>) {
        held = if (k in held) held - k else held + k
    }

    fun tap(scan: Int, extended: Boolean = false) {
        held.forEach { Remote.key(it.first, it.second, true) }
        Remote.tap(scan, extended)
        held.reversed().forEach { Remote.key(it.first, it.second, false) }
        held = setOf()
    }

    fun type(t: String) {
        if (t.isEmpty()) return
        // Com Ctrl, Alt ou Windows presos é um atalho: precisa ser tecla, não letra.
        val i = ROWS.indexOf(t[0].lowercaseChar())
        if (held.isNotEmpty() && t.length == 1 && i >= 0) tap(i + 2) else Remote.send("Text", t)
    }

    fun key(e: KeyEvent): Boolean {
        val down = e.action == KeyEvent.ACTION_DOWN
        when (e.keyCode) {
            KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN, KeyEvent.KEYCODE_VOLUME_MUTE, KeyEvent.KEYCODE_POWER, KeyEvent.KEYCODE_BACK -> return false
        }
        val s = e.scanCode
        if (s in 1..88) {
            Remote.key(s, false, down)
            return true
        }
        if (s == 89) { // tecla /? do teclado brasileiro
            Remote.key(0x73, false, down)
            return true
        }
        EXTENDED[s]?.let {
            Remote.key(it, true, down)
            return true
        }
        // Teclado da tela, que não tem código físico.
        if (s != 0 || !down) return s == 0
        when (e.keyCode) {
            KeyEvent.KEYCODE_DEL -> tap(0x0E)
            KeyEvent.KEYCODE_ENTER -> tap(0x1C)
            KeyEvent.KEYCODE_TAB -> tap(0x0F)
            else -> if (e.unicodeChar > 0) type(String(Character.toChars(e.unicodeChar))) else return false
        }
        return true
    }
}

/** Vista invisível que recebe o que se digita no teclado da tela. */
class Typing(ctx: Context) : View(ctx) {
    init {
        isFocusable = true
        isFocusableInTouchMode = true
    }

    private val ime get() = context.getSystemService(InputMethodManager::class.java)

    fun open(on: Boolean) {
        if (on) {
            requestFocus()
            ime.showSoftInput(this, 0)
        } else ime.hideSoftInputFromWindow(windowToken, 0)
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(o: EditorInfo): BaseInputConnection {
        o.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
        o.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_ENTER_ACTION
        return object : BaseInputConnection(this, false) {
            private var composing = ""

            /** Alguns teclados reescrevem a palavra a cada letra: manda só a diferença. */
            private fun replace(new: String) {
                val same = composing.commonPrefixWith(new).length
                repeat(composing.length - same) { Keys.tap(0x0E) }
                Keys.type(new.substring(same))
            }

            override fun setComposingText(t: CharSequence, p: Int): Boolean {
                replace(t.toString())
                composing = t.toString()
                return true
            }

            override fun commitText(t: CharSequence, p: Int): Boolean {
                replace(t.toString())
                composing = ""
                return true
            }

            override fun finishComposingText(): Boolean {
                composing = ""
                return true
            }

            override fun deleteSurroundingText(before: Int, after: Int): Boolean {
                repeat(before) { Keys.tap(0x0E) }
                return true
            }

            override fun performEditorAction(a: Int): Boolean {
                Keys.tap(0x1C)
                return true
            }
        }
    }
}
