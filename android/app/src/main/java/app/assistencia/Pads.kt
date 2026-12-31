package app.assistencia

import android.content.Context
import android.hardware.input.InputManager
import android.os.Build
import android.os.CombinedVibration
import android.os.VibrationEffect
import android.os.Vibrator
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlin.math.abs

/** Controles de jogo ligados ao aparelho, por Bluetooth ou cabo, na forma do Xbox. */
object Pads : InputManager.InputDeviceListener {
    private class Slot(val device: Int) {
        var buttons = 0 // apertados por tecla
        var hat = 0 // direcional que chega como eixo
        var lt = 0
        var rt = 0
        val sticks = IntArray(4)
        var sent: List<Int>? = null
    }

    private val slots = arrayOfNulls<Slot>(4) // o limite do XInput; `PADS` em proto.rs
    private lateinit var im: InputManager

    /** Nomes, para a pessoa saber que o controle foi achado. */
    var names by mutableStateOf(listOf<String>()); private set

    private val BUTTONS = mapOf(
        KeyEvent.KEYCODE_DPAD_UP to 0x1, KeyEvent.KEYCODE_DPAD_DOWN to 0x2, KeyEvent.KEYCODE_DPAD_LEFT to 0x4, KeyEvent.KEYCODE_DPAD_RIGHT to 0x8,
        KeyEvent.KEYCODE_BUTTON_START to 0x10, KeyEvent.KEYCODE_BUTTON_SELECT to 0x20, KeyEvent.KEYCODE_BUTTON_THUMBL to 0x40, KeyEvent.KEYCODE_BUTTON_THUMBR to 0x80,
        KeyEvent.KEYCODE_BUTTON_L1 to 0x100, KeyEvent.KEYCODE_BUTTON_R1 to 0x200, KeyEvent.KEYCODE_BUTTON_MODE to 0x400,
        KeyEvent.KEYCODE_BUTTON_A to 0x1000, KeyEvent.KEYCODE_BUTTON_B to 0x2000, KeyEvent.KEYCODE_BUTTON_X to 0x4000, KeyEvent.KEYCODE_BUTTON_Y to 0x8000,
    )

    fun init(ctx: Context) {
        im = ctx.getSystemService(InputManager::class.java)
        im.registerInputDeviceListener(this, null)
        look()
    }

    private fun isPad(d: InputDevice?): Boolean {
        if (d == null || d.isVirtual) return false
        val s = d.sources
        val pad = s and InputDevice.SOURCE_GAMEPAD == InputDevice.SOURCE_GAMEPAD || s and InputDevice.SOURCE_JOYSTICK == InputDevice.SOURCE_JOYSTICK
        // Leitores de digital e botões do celular às vezes se dizem controles.
        return pad && (d.hasKeys(KeyEvent.KEYCODE_BUTTON_A)[0] || d.getMotionRange(MotionEvent.AXIS_X, InputDevice.SOURCE_JOYSTICK) != null)
    }

    private fun look() {
        names = im.inputDeviceIds.map { im.getInputDevice(it) }.filter(::isPad).map { it!!.name }
    }

    override fun onInputDeviceAdded(id: Int) {
        look()
        announce()
    }

    override fun onInputDeviceChanged(id: Int) = look()

    override fun onInputDeviceRemoved(id: Int) {
        look()
        val i = slots.indexOfFirst { it?.device == id }
        if (i >= 0) {
            slots[i] = null
            Remote.send("PadGone", i)
        }
    }

    /** Liga já os controles no PC: há jogos que só os procuram ao abrir. */
    fun announce() {
        if (Remote.phase == Remote.Phase.On) im.inputDeviceIds.filter { isPad(im.getInputDevice(it)) }.forEach { slot(it)?.let(::send) }
    }

    fun forget() = slots.fill(null)

    private fun slot(device: Int): Int? {
        val i = slots.indexOfFirst { it?.device == device }.takeIf { it >= 0 } ?: slots.indexOf(null).takeIf { it >= 0 } ?: return null
        if (slots[i] == null) slots[i] = Slot(device)
        return i
    }

    private fun send(i: Int) {
        val s = slots[i]!!
        val now = listOf(s.buttons or s.hat, s.lt, s.rt) + s.sticks.toList()
        if (now == s.sent) return
        s.sent = now
        Native.pad(i, now[0], now[1], now[2], now[3], now[4], now[5], now[6])
    }

    private fun has(d: InputDevice, axis: Int) = d.getMotionRange(axis, InputDevice.SOURCE_JOYSTICK) != null

    fun key(e: KeyEvent): Boolean {
        val d = e.device
        if (!isPad(d)) return false
        // Um teclado com direcional também manda DPAD.
        if (!KeyEvent.isGamepadButton(e.keyCode) && e.keyCode !in BUTTONS) return false
        val i = slot(e.deviceId) ?: return true
        val s = slots[i]!!
        val down = e.action == KeyEvent.ACTION_DOWN
        when (e.keyCode) {
            // Gatilhos: só valem como botão se o controle não diz o quanto foram apertados.
            KeyEvent.KEYCODE_BUTTON_L2 -> if (!has(d, MotionEvent.AXIS_LTRIGGER) && !has(d, MotionEvent.AXIS_BRAKE)) s.lt = if (down) 255 else 0
            KeyEvent.KEYCODE_BUTTON_R2 -> if (!has(d, MotionEvent.AXIS_RTRIGGER) && !has(d, MotionEvent.AXIS_GAS)) s.rt = if (down) 255 else 0
            else -> BUTTONS[e.keyCode]?.let { s.buttons = if (down) s.buttons or it else s.buttons and it.inv() }
        }
        send(i)
        return true
    }

    fun motion(e: MotionEvent): Boolean {
        val d = e.device
        if (!e.isFromSource(InputDevice.SOURCE_JOYSTICK) || !isPad(d)) return false
        val i = slot(e.deviceId) ?: return true
        val s = slots[i]!!
        fun stick(axis: Int, sign: Int = 1): Int {
            val v = e.getAxisValue(axis)
            val rest = d.getMotionRange(axis, e.source)?.flat ?: 0f
            return if (abs(v) <= rest) 0 else (v.coerceIn(-1f, 1f) * 32767).toInt() * sign
        }
        fun trigger(a: Int, b: Int) = (maxOf(e.getAxisValue(a), e.getAxisValue(b)).coerceIn(0f, 1f) * 255).toInt()
        // Para baixo é positivo no Android e negativo no Xbox.
        s.sticks[0] = stick(MotionEvent.AXIS_X)
        s.sticks[1] = stick(MotionEvent.AXIS_Y, -1)
        val z = has(d, MotionEvent.AXIS_Z)
        s.sticks[2] = stick(if (z) MotionEvent.AXIS_Z else MotionEvent.AXIS_RX)
        s.sticks[3] = stick(if (z) MotionEvent.AXIS_RZ else MotionEvent.AXIS_RY, -1)
        if (has(d, MotionEvent.AXIS_LTRIGGER) || has(d, MotionEvent.AXIS_BRAKE)) s.lt = trigger(MotionEvent.AXIS_LTRIGGER, MotionEvent.AXIS_BRAKE)
        if (has(d, MotionEvent.AXIS_RTRIGGER) || has(d, MotionEvent.AXIS_GAS)) s.rt = trigger(MotionEvent.AXIS_RTRIGGER, MotionEvent.AXIS_GAS)
        val (x, y) = e.getAxisValue(MotionEvent.AXIS_HAT_X) to e.getAxisValue(MotionEvent.AXIS_HAT_Y)
        s.hat = (if (y < -0.5f) 1 else 0) or (if (y > 0.5f) 2 else 0) or (if (x < -0.5f) 4 else 0) or (if (x > 0.5f) 8 else 0)
        send(i)
        return true
    }

    /** O jogo mandou vibrar: motor forte e motor fraco, de 0 a 255. Vale até a próxima ordem. */
    fun rumble(i: Int, big: Int, small: Int) {
        val d = slots.getOrNull(i)?.let { im.getInputDevice(it.device) } ?: return
        fun effect(v: Vibrator, power: Int) = VibrationEffect.createOneShot(10_000, if (v.hasAmplitudeControl()) power else VibrationEffect.DEFAULT_AMPLITUDE)
        if (Build.VERSION.SDK_INT >= 31 && d.vibratorManager.vibratorIds.size >= 2) {
            val m = d.vibratorManager
            m.cancel()
            val c = CombinedVibration.startParallel()
            val on = m.vibratorIds.zip(listOf(big, small)).filter { it.second > 0 }
            on.forEach { (id, p) -> c.addVibrator(id, effect(m.getVibrator(id), p)) }
            if (on.isNotEmpty()) m.vibrate(c.combine())
            return
        }
        @Suppress("DEPRECATION")
        val v = d.vibrator
        v.cancel()
        if (v.hasVibrator() && maxOf(big, small) > 0) v.vibrate(effect(v, maxOf(big, small)))
    }
}
