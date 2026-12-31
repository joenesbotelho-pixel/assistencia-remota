package app.assistencia

import android.content.res.AssetManager
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale

// As cores de `theme.rs`: do fundo para a frente, cada camada é mais clara.
val BASE = Color(0xFF091214)
val SURFACE = Color(0xFF111F22)
val CARD = Color(0xFF192C30)
val LIFT = Color(0xFF243D42)
val TEXT = Color(0xFFEEF4F0)
val DIM = Color(0xFF8FA9A5)
val INK = Color(0xFF141816)
val AMBER = Color(0xFFFFC062)
val EMBER = Color(0xFFF09234)
val RED = Color(0xFFF26D62)
val GREEN = Color(0xFF63D69E)

/** Ícones Phosphor, os mesmos de `icons.rs`. */
enum class Ic(code: Int) {
    Screen(0xe58a), Link(0xe2e6), Close(0xe4f6), Paste(0xe198), Pad(0xe26e), Keyboard(0xe2d8), More(0xe1fe);

    val glyph = String(Character.toChars(code))
}

private lateinit var icons: FontFamily
private lateinit var figtree: FontFamily

@Composable
fun Theme(content: @Composable () -> Unit) {
    val assets: AssetManager = LocalContext.current.assets
    if (!::icons.isInitialized) {
        figtree = FontFamily(Font("Figtree-Medium.ttf", assets, FontWeight.Normal), Font("Figtree-SemiBold.ttf", assets, FontWeight.SemiBold), Font("Figtree-Bold.ttf", assets, FontWeight.Bold))
        icons = FontFamily(Font("Phosphor-Fill.ttf", assets, FontWeight.Normal), Font("Phosphor-Bold.ttf", assets, FontWeight.Bold))
    }
    val colors = darkColorScheme(
        primary = AMBER, onPrimary = INK, background = BASE, onBackground = TEXT, surface = SURFACE, onSurface = TEXT, onSurfaceVariant = DIM,
        surfaceContainer = CARD, surfaceContainerHigh = SURFACE, surfaceContainerHighest = CARD, outline = LIFT, error = RED, inverseSurface = LIFT, inverseOnSurface = TEXT,
    )
    val t = TextStyle(fontFamily = figtree, fontSize = 16.sp, color = TEXT)
    val type = Typography(bodyLarge = t, bodyMedium = t.copy(fontSize = 15.sp), bodySmall = t.copy(fontSize = 13.sp), labelLarge = t.copy(fontWeight = FontWeight.SemiBold, fontSize = 15.sp), headlineSmall = t.copy(fontWeight = FontWeight.Bold, fontSize = 22.sp))
    MaterialTheme(colors, typography = type, content = content)
}

@Composable
fun Title(s: String, size: Int = 26, modifier: Modifier = Modifier) = Text(s, modifier, fontSize = size.sp, fontWeight = FontWeight.Bold)

@Composable
fun Caption(s: String) = Text(s, Modifier.padding(top = 14.dp, bottom = 2.dp), color = DIM, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)

@Composable
fun Glyph(i: Ic, size: Dp = 22.dp, color: Color = TEXT) {
    // Cheios, estes viram caixas e perdem o desenho.
    val line = i in setOf(Ic.Link, Ic.Close, Ic.More)
    val sp = with(LocalDensity.current) { size.toSp() }
    Text(i.glyph, Modifier.clearAndSetSemantics {}, color = color, fontSize = sp, lineHeight = sp, fontFamily = icons, fontWeight = if (line) FontWeight.Bold else FontWeight.Normal)
}

enum class Tone(val top: Color, val bottom: Color, val ink: Color) {
    Quiet(Color.Transparent, Color.Transparent, DIM),
    Plain(LIFT, LIFT, TEXT),
    Accent(AMBER, EMBER, INK),
    Go(Color(0xFF7BE3B0), Color(0xFF46BC83), INK),
    Danger(Color(0xFFF98579), Color(0xFFDB5148), Color.White),
    Off(Color(0xFF4A2A2C), Color(0xFF4A2A2C), Color(0xFFFF9187)),
}

@Composable
fun Button(label: String, tone: Tone = Tone.Plain, modifier: Modifier = Modifier, icon: Ic? = null, onClick: () -> Unit) {
    Row(
        modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(14.dp)).background(Brush.verticalGradient(listOf(tone.top, tone.bottom))).clickable(role = Role.Button, onClick = onClick).padding(horizontal = 18.dp, vertical = 12.dp),
        Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally), Alignment.CenterVertically,
    ) {
        icon?.let { Glyph(it, 20.dp, tone.ink) }
        Text(label, color = tone.ink, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
    }
}

@Composable
fun IconButton(i: Ic, label: String, tone: Tone = Tone.Quiet, size: Dp = 48.dp, onClick: () -> Unit) {
    Box(
        Modifier.size(size).clip(RoundedCornerShape(size * 0.36f)).background(Brush.verticalGradient(listOf(tone.top, tone.bottom))).clickable(role = Role.Button, onClick = onClick).semantics { contentDescription = label },
        Alignment.Center,
    ) { Glyph(i, size * 0.46f, tone.ink) }
}

/** Marca do app: uma tela com um ponteiro. */
@Composable
fun Mark(size: Dp) = Box(Modifier.size(size).clip(RoundedCornerShape(size * 0.32f)).background(Brush.verticalGradient(listOf(AMBER, EMBER))), Alignment.Center) { Glyph(Ic.Screen, size * 0.62f, INK) }

@Composable
fun Field(label: String, value: String, modifier: Modifier = Modifier, hint: String = "", single: Boolean = true, onChange: (String) -> Unit) = TextField(
    value, onChange, modifier.fillMaxWidth(), label = if (label.isEmpty()) null else ({ Text(label) }), placeholder = { Text(hint, color = DIM) }, singleLine = single, maxLines = if (single) 1 else 5,
    shape = RoundedCornerShape(14.dp),
    colors = TextFieldDefaults.colors(focusedContainerColor = CARD, unfocusedContainerColor = CARD, unfocusedIndicatorColor = Color.Transparent, focusedIndicatorColor = Color.Transparent),
)
