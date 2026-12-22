package dev.glassdrop

import android.provider.Settings
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.ClipOp
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.addOutline
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

val Ink = Color(0xFF14141A)
val InkSoft = Color(0xFF4A4858)
val Ground = Color(0xFFECE7F6)

/**
 * Verre épais et clair, comme sur l'app Windows : voile blanc translucide,
 * reflet fort en haut du bord, ombre douce violacée.
 */
fun Modifier.glass(shape: Shape, fill: Float = 0.42f, elevation: Dp = 16.dp): Modifier = this
    .drawBehind {
        // Ombre douce dessinée à la main, seulement à l'extérieur de la forme :
        // une ombre système se verrait à travers le verre translucide.
        val path = Path().apply { addOutline(shape.createOutline(size, layoutDirection, this@drawBehind)) }
        val e = elevation.toPx()
        if (e > 0f) clipPath(path, ClipOp.Difference) {
            translate(top = e * 0.35f) {
                val steps = 7
                for (i in 1..steps) {
                    drawPath(path, Color(0xFF1E143C).copy(alpha = 0.016f), style = Stroke(width = e * 1.8f * i / steps))
                }
            }
        }
    }
    .clip(shape)
    .background(Color.White.copy(alpha = fill))
    .drawBehind {
        drawRect(
            Brush.verticalGradient(
                0f to Color.White.copy(alpha = 0.38f),
                0.5f to Color.White.copy(alpha = 0f),
            ),
        )
    }
    .border(
        1.dp,
        Brush.verticalGradient(listOf(Color.White.copy(alpha = 0.98f), Color.White.copy(alpha = 0.32f))),
        shape,
    )

/** Fond : grandes taches de couleur très floues qui dérivent lentement. */
@Composable
fun GlassBackground(modifier: Modifier = Modifier) {
    val ctx = LocalContext.current
    val animate = remember {
        Settings.Global.getFloat(ctx.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) > 0f
    }
    val t by rememberInfiniteTransition(label = "fond").animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(tween(14000, easing = LinearEasing), RepeatMode.Reverse),
        label = "dérive",
    )
    val k = if (animate) t else 0.5f
    Canvas(modifier.fillMaxSize()) {
        drawRect(Ground)
        val w = size.width
        val h = size.height
        fun blob(c: Color, x: Float, y: Float, r: Float) {
            drawCircle(
                Brush.radialGradient(listOf(c, c.copy(alpha = 0.55f), c.copy(alpha = 0f)), center = Offset(x, y), radius = r),
                radius = r,
                center = Offset(x, y),
            )
        }
        blob(Color(0xFFFF9466), w * (-0.12f + 0.08f * k), h * (0.52f + 0.04f * k), w * 0.95f)
        blob(Color(0xFF7B93FF), w * (1.05f - 0.06f * k), h * (0.06f + 0.03f * k), w * 0.9f)
        blob(Color(0xFF3FD6B4), w * (0.78f - 0.05f * k), h * (1.0f - 0.03f * k), w * 0.75f)
        blob(Color(0xFFFFD35C), w * (0.28f + 0.06f * k), h * (-0.04f + 0.02f * k), w * 0.6f)
    }
}
