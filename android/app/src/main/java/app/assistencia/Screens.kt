package app.assistencia

import android.app.Activity
import android.content.ClipboardManager
import android.content.pm.ActivityInfo
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowInsetsController
import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerType
import androidx.compose.ui.input.pointer.isSecondaryPressed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView

@Composable
fun Screen() = when (Remote.phase) {
    Remote.Phase.On -> Session()
    else -> Home()
}

@Composable
private fun Home() {
    val ctx = LocalContext.current
    val busy = Remote.phase != Remote.Phase.Home
    BackHandler(busy) { Remote.leave() }
    Box(Modifier.fillMaxSize().background(BASE).safeDrawingPadding().imePadding(), Alignment.TopCenter) {
        Column(Modifier.widthIn(max = 560.dp).fillMaxWidth().verticalScroll(rememberScrollState()).padding(24.dp), Arrangement.spacedBy(14.dp)) {
            Row(Modifier.padding(vertical = 8.dp), Arrangement.spacedBy(14.dp), Alignment.CenterVertically) {
                Mark(52.dp)
                Title("Assistência Remota", 24)
            }
            if (busy) {
                Title(if (Remote.phase == Remote.Phase.Asking) "Conectado. Falta a outra pessoa aceitar." else "Procurando o computador…", 19)
                Button("Cancelar", Tone.Plain, Modifier.fillMaxWidth()) { Remote.leave() }
                return@Column
            }
            Text("No computador, abra a Assistência Remota, clique em “Compartilhar esta tela” e mande o link para este celular.", color = DIM)
            Field("Seu nome", Remote.name) { Remote.name = it }
            Field("Link", Remote.link, hint = "assistencia:?pc=…", single = false) { Remote.link = it }
            Button("Colar link", Tone.Plain, Modifier.fillMaxWidth(), Ic.Paste) {
                ctx.getSystemService(ClipboardManager::class.java).primaryClip?.getItemAt(0)?.text?.let { t ->
                    // A mensagem pode trazer mais texto em volta.
                    Remote.link = Regex("assistencia:\\?\\S+").find(t)?.value ?: t.toString().take(400)
                }
            }
            Button("Conectar", Tone.Accent, Modifier.fillMaxWidth(), Ic.Link) { Remote.connect() }
            if (Remote.problem.isNotEmpty()) Text(Remote.problem, color = RED)
            Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(SURFACE).padding(16.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
                Glyph(Ic.Pad, 26.dp, if (Pads.names.isEmpty()) DIM else GREEN)
                if (Pads.names.isEmpty()) Text("Para jogar com controle, ligue-o nos ajustes de Bluetooth do celular. Ele aparece aqui.", color = DIM, fontSize = 14.sp)
                else Text("Controle ligado: ${Pads.names.joinToString()}", fontSize = 14.sp)
            }
        }
    }
}

@Composable
private fun Session() {
    val activity = LocalContext.current as Activity
    var bar by remember { mutableStateOf(true) }
    var typing by remember { mutableStateOf(false) }
    var editor by remember { mutableStateOf<Typing?>(null) }
    BackHandler { if (typing) { typing = false; editor?.open(false) } else bar = !bar }
    DisposableEffect(Unit) {
        val w = activity.window
        activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        w.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        fullScreen(activity, true)
        onDispose {
            editor?.open(false)
            fullScreen(activity, false)
            w.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
    }
    Box(Modifier.fillMaxSize().background(Color.Black)) {
        AndroidView({ c -> Typing(c).also { editor = it } }, Modifier.size(1.dp))
        val (w, h) = Player.size
        // Com o teclado aberto, sobe a imagem para o ponteiro ficar na parte que sobra.
        val ime = WindowInsets.ime.getBottom(LocalDensity.current)
        Box(Modifier.align(Alignment.Center).aspectRatio(w.toFloat() / h).graphicsLayer {
            translationY = if (ime == 0) 0f else (size.height - ime) * 0.75f - size.height * Remote.at.y
        }) {
            AndroidView({ c ->
                SurfaceView(c).apply {
                    holder.addCallback(object : SurfaceHolder.Callback {
                        override fun surfaceCreated(s: SurfaceHolder) = Player.show(s.surface)
                        override fun surfaceChanged(s: SurfaceHolder, f: Int, w: Int, h: Int) {}
                        override fun surfaceDestroyed(s: SurfaceHolder) = Player.show(null)
                    })
                }
            }, Modifier.fillMaxSize())
            Canvas(Modifier.fillMaxSize()) {
                val p = Remote.pointer ?: return@Canvas
                if (Remote.game) return@Canvas
                val k = 1.4f // o ponteiro do PC é pequeno demais em um celular
                listOfNotNull(Remote.theirs, Remote.at).forEach { at ->
                    val o = Offset(at.x * size.width, at.y * size.height) - p.hot * k
                    drawImage(p.image, dstOffset = IntOffset(o.x.toInt(), o.y.toInt()), dstSize = IntSize((p.image.width * k).toInt(), (p.image.height * k).toInt()))
                }
            }
        }
        Box(Modifier.fillMaxSize().touch())
        if (bar) Controls(Modifier.align(Alignment.TopCenter), typing, { typing = !typing; editor?.open(typing) }) { bar = false }
        else Box(Modifier.align(Alignment.TopCenter).padding(4.dp)) { IconButton(Ic.More, "Mostrar controles", Tone.Plain, 40.dp) { bar = true } }
    }
}

@Composable
private fun Controls(modifier: Modifier, typing: Boolean, keyboard: () -> Unit, hide: () -> Unit) {
    Column(modifier.padding(6.dp).clip(RoundedCornerShape(18.dp)).background(SURFACE.copy(alpha = 0.94f)).padding(8.dp), Arrangement.spacedBy(6.dp), Alignment.CenterHorizontally) {
        if (!typing) Row(Modifier.horizontalScroll(rememberScrollState()), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
            Button("Teclado", icon = Ic.Keyboard, onClick = keyboard)
            Button("Outro monitor", icon = Ic.Screen) { Remote.send("NextMonitor") }
            Button("Esconder", onClick = hide)
            Button("Encerrar", Tone.Danger, icon = Ic.Close) { Remote.leave() }
        }
        if (typing) {
            Row(Modifier.horizontalScroll(rememberScrollState()), Arrangement.spacedBy(6.dp)) {
                IconButton(Ic.Close, "Fechar teclado", Tone.Plain, onClick = keyboard)
                listOf("Ctrl" to Keys.CTRL, "Alt" to Keys.ALT, "Win" to Keys.WIN).forEach { (t, k) -> Button(t, if (k in Keys.held) Tone.Accent else Tone.Plain) { Keys.hold(k) } }
                Button("Esc") { Keys.tap(0x01) }
                Button("Tab") { Keys.tap(0x0F) }
                Button("Del") { Keys.tap(0x53, true) }
                listOf("←" to 0x4B, "↑" to 0x48, "↓" to 0x50, "→" to 0x4D).forEach { (t, k) -> Button(t) { Keys.tap(k, true) } }
            }
            return@Column
        }
        val pad = when {
            Pads.names.isEmpty() -> null
            Remote.pads == true -> "Controle pronto: ${Pads.names.joinToString()}"
            Remote.pads == false -> "Para usar o controle, o computador precisa do driver ViGEmBus. A janela do app no PC mostra onde baixar."
            else -> "Para usar o controle, atualize o app no computador."
        }
        pad?.let { Text(it, color = if (Remote.pads == true) GREEN else AMBER, fontSize = 13.sp) }
        Text(Remote.info.ifEmpty { "Arraste o dedo para mover o ponteiro. Um toque clica, dois dedos clicam com o direito ou rolam a página." }, color = DIM, fontSize = 13.sp)
    }
}

/**
 * A tela vira um touchpad: arrastar move, tocar clica, tocar e arrastar logo em seguida
 * segura o botão, dois dedos rolam ou, só tocando, clicam com o direito. Um mouse de
 * verdade aponta direto.
 */
private fun Modifier.touch() = pointerInput(Unit) {
    var lastTap = 0L
    val slop = viewConfiguration.touchSlop
    fun side() = Player.size.let { (w, h) ->
        val k = minOf(size.width.toFloat() / w, size.height.toFloat() / h)
        Offset(w * k, h * k)
    }
    awaitEachGesture {
        val first = awaitFirstDown(requireUnconsumed = false)
        val pic = side()
        if (first.type == PointerType.Mouse) {
            val b = if (currentEvent.buttons.isSecondaryPressed) 1 else 0
            fun point(p: Offset) = Remote.move(Offset((p.x - (size.width - pic.x) / 2) / pic.x, (p.y - (size.height - pic.y) / 2) / pic.y))
            if (!Remote.game) point(first.position)
            Remote.button(b, true)
            while (true) {
                val c = awaitPointerEvent().changes.first()
                if (Remote.game) c.positionChange().let { Remote.slide(it.x, it.y) } else point(c.position)
                if (!c.pressed) break
            }
            Remote.button(b, false)
            return@awaitEachGesture
        }
        val hold = first.uptimeMillis - lastTap < 250
        if (hold) Remote.button(0, true)
        var most = 1
        var moved = false
        var path = Offset.Zero
        var wheel = 0f
        var end = first.uptimeMillis
        while (true) {
            val e = awaitPointerEvent()
            val on = e.changes.filter { it.pressed }
            end = e.changes.first().uptimeMillis
            if (on.isEmpty()) break
            most = maxOf(most, on.size)
            val d = on.first().positionChange()
            path += d
            if (!moved && path.getDistance() < slop) continue
            moved = true
            if (most >= 2) {
                wheel += d.y * 2.5f
                val n = (wheel / 30).toInt() * 30
                if (n != 0) Remote.wheel(n)
                wheel -= n
            } else if (Remote.game) Remote.slide(d.x * 1.5f, d.y * 1.5f)
            else Remote.move(Remote.at + Offset(d.x * 1.4f / pic.x, d.y * 1.4f / pic.y))
        }
        val tap = !moved && end - first.uptimeMillis < 300
        when {
            hold -> Remote.button(0, false)
            tap && most == 2 -> Remote.click(1)
            tap -> Remote.click(0)
        }
        lastTap = if (tap && most == 1 && !hold) end else 0
    }
}

private fun fullScreen(a: Activity, on: Boolean) {
    val w = a.window
    if (android.os.Build.VERSION.SDK_INT >= 30) {
        val c = w.insetsController ?: return
        c.systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        if (on) c.hide(android.view.WindowInsets.Type.systemBars()) else c.show(android.view.WindowInsets.Type.systemBars())
    } else {
        @Suppress("DEPRECATION")
        w.decorView.systemUiVisibility = if (on) 0x1706 else 0x700
    }
}
