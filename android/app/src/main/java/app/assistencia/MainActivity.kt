package app.assistencia

import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import android.view.KeyEvent
import android.view.MotionEvent
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(SystemBarStyle.dark(Color.TRANSPARENT), SystemBarStyle.dark(Color.TRANSPARENT))
        Remote.init(this)
        if (savedInstanceState == null) open(intent)
        setContent { Theme { Screen() } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        open(intent)
    }

    private fun open(i: Intent) {
        if (Remote.phase == Remote.Phase.Home) i.data?.let { Remote.link = it.toString() }
    }

    private val on get() = Remote.phase == Remote.Phase.On

    // Antes das telas: senão o Android usaria o direcional para andar pelos botões daqui.
    override fun dispatchKeyEvent(e: KeyEvent) = on && (Pads.key(e) || Keys.key(e)) || super.dispatchKeyEvent(e)

    override fun dispatchGenericMotionEvent(e: MotionEvent) = on && Pads.motion(e) || super.dispatchGenericMotionEvent(e)

    override fun onPause() {
        super.onPause()
        if (on) Remote.paused()
    }

    override fun onResume() {
        super.onResume()
        Pads.announce()
    }
}
