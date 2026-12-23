package dev.glassdrop

import android.graphics.Bitmap
import android.net.Uri
import android.util.Size
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Laptop
import androidx.compose.material.icons.outlined.PhoneAndroid
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlin.math.cos
import kotlin.math.sin

val Accent = Color(0xFF3B6CF6)

/** Ce qu'une bulle d'appareil doit montrer pendant un envoi. */
data class BubbleState(val progress: Float? = null, val status: String? = null, val result: Boolean? = null)

/** État d'envoi vers `d`, déduit de l'îlot et de la cible courante. */
fun bubbleState(d: Device, island: Island, target: String?): BubbleState {
    if (target != d.id) return BubbleState()
    return when (island) {
        is Island.Waiting -> BubbleState(-1f, if (island.to.contains("Wi-Fi")) "Connexion…" else "En attente…")
        is Island.Sending -> {
            val p = if (island.size > 0) island.sent.toFloat() / island.size else 0f
            BubbleState(p, "${(p * 100).toInt()} %")
        }
        is Island.Done -> if (island.incoming) BubbleState() else BubbleState(null, if (island.ok) "Envoyé" else island.message.take(22), island.ok)
        else -> BubbleState()
    }
}

/** Bulle d'appareil en verre, avec anneau de progression et apparition élastique. */
@Composable
fun DeviceBubble(d: Device, state: BubbleState, size: Dp = 64.dp, onClick: () -> Unit) {
    val appear = remember { Animatable(0.3f) }
    LaunchedEffect(Unit) { appear.animateTo(1f, spring(dampingRatio = 0.5f, stiffness = 300f)) }
    val press by animateFloatAsState(if (state.progress != null) 0.94f else 1f, spring(0.6f, 400f), label = "appui")
    val spin by rememberInfiniteTransition(label = "attente").animateFloat(
        0f, 360f, infiniteRepeatable(tween(1100, easing = LinearEasing)), label = "rotation",
    )
    Column(
        Modifier
            .width(size + 30.dp)
            .graphicsLayer { scaleX = appear.value; scaleY = appear.value; alpha = appear.value.coerceIn(0f, 1f) }
            .clickable(remember { MutableInteractionSource() }, null, onClick = onClick),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(Modifier.size(size + 10.dp), contentAlignment = Alignment.Center) {
            val p = state.progress
            if (p != null) {
                Canvas(Modifier.size(size + 10.dp)) {
                    val w = 3.dp.toPx()
                    drawCircle(Ink.copy(alpha = 0.10f), style = Stroke(w))
                    if (p < 0f) drawArc(Ink, spin, 80f, false, style = Stroke(w, cap = StrokeCap.Round))
                    else drawArc(Ink, -90f, 360f * p.coerceIn(0.02f, 1f), false, style = Stroke(w, cap = StrokeCap.Round))
                }
            }
            Box(
                Modifier.size(size).graphicsLayer { scaleX = press; scaleY = press }
                    .bubble(CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                val icon = when (state.result) {
                    true -> Icons.Outlined.Check
                    false -> Icons.Outlined.Close
                    null -> if (d.isPhone) Icons.Outlined.PhoneAndroid else Icons.Outlined.Laptop
                }
                Icon(icon, null, tint = Ink, modifier = Modifier.size(size * 0.44f))
            }
            if (d.lan == null && state.progress == null) {
                Box(
                    Modifier.align(Alignment.TopEnd).padding(top = 6.dp, end = 6.dp).size(12.dp)
                        .clip(CircleShape).background(Color.White).padding(2.dp).clip(CircleShape).background(Accent),
                )
            }
        }
        Spacer(Modifier.height(4.dp))
        Text(d.name, color = Ink, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center, modifier = Modifier.background(Ground).padding(horizontal = 4.dp))
        Text(
            state.status ?: if (d.lan != null) "Même Wi-Fi" else "À proximité",
            color = if (state.result == false) Color(0xFFD63B3B) else InkSoft, fontSize = 11.sp, maxLines = 1,
            modifier = Modifier.background(Ground).padding(horizontal = 4.dp),
        )
    }
}

/** Ondes qui partent du centre : "on cherche". */
@Composable
fun Ripples(modifier: Modifier = Modifier, color: Color = Line) {
    val t by rememberInfiniteTransition(label = "ondes").animateFloat(
        0f, 1f, infiniteRepeatable(tween(3200, easing = LinearEasing), RepeatMode.Restart), label = "onde",
    )
    Canvas(modifier) {
        val maxR = size.minDimension / 2f
        for (i in 0 until 3) {
            val k = (t + i / 3f) % 1f
            drawCircle(color.copy(alpha = color.alpha * (1f - k)), radius = maxR * (0.25f + 0.75f * k), style = Stroke(1.5.dp.toPx()))
        }
        for (r in listOf(0.42f, 0.72f, 1f)) drawCircle(color, radius = maxR * r, style = Stroke(1.dp.toPx()))
    }
}

/**
 * Radar : ce téléphone au centre, les appareils proches en orbite.
 * Touchez un appareil pour lui envoyer des fichiers.
 */
@Composable
fun Radar(me: String, devices: List<Device>, stateOf: (Device) -> BubbleState, onTap: (Device) -> Unit, modifier: Modifier = Modifier) {
    BoxWithConstraints(modifier, contentAlignment = Alignment.Center) {
        val side = minOf(maxWidth, maxHeight)
        Ripples(Modifier.size(side))
        // Moi, au centre.
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            Box(Modifier.size(62.dp).clip(CircleShape).background(Ink), contentAlignment = Alignment.Center) {
                Icon(Icons.Outlined.PhoneAndroid, null, tint = Color.White, modifier = Modifier.size(28.dp))
            }
            Spacer(Modifier.height(4.dp))
            Text("Moi", color = InkSoft, fontSize = 12.sp, fontWeight = FontWeight.Medium)
        }
        val shown = devices.take(8)
        shown.forEachIndexed { i, d ->
            val inner = shown.size > 5 && i >= 5
            val ringCount = if (shown.size > 5) (if (inner) shown.size - 5 else 5) else shown.size
            val idx = if (inner) i - 5 else i
            val radius = side * (if (inner) 0.2f else 0.33f)
            val a = Math.toRadians((-90.0 + 360.0 * idx / ringCount) + if (inner) 36.0 else 0.0)
            Box(Modifier.offset(x = radius * cos(a).toFloat(), y = radius * sin(a).toFloat())) {
                DeviceBubble(d, stateOf(d), size = if (inner) 52.dp else 58.dp) { onTap(d) }
            }
        }
    }
}

/** Miniature d'image ou de vidéo (MediaStore ou partage), sinon badge d'extension. */
@Composable
fun FileThumb(name: String, uri: Uri?, size: Dp = 46.dp) {
    val ctx = LocalContext.current
    val bmp by produceState<Bitmap?>(null, uri) {
        value = if (uri == null) null else withContext(Dispatchers.IO) {
            runCatching { ctx.contentResolver.loadThumbnail(uri, Size(200, 200), null) }.getOrNull()
        }
    }
    val b = bmp
    if (b != null) {
        Image(
            b.asImageBitmap(), null, contentScale = ContentScale.Crop,
            modifier = Modifier.size(size).clip(RoundedCornerShape(size * 0.24f)),
        )
    } else {
        FileBadge(name, size)
    }
}

fun extColor(name: String): Color = when (name.substringAfterLast('.', "").lowercase()) {
    "pdf" -> Color(0xFFE5484D)
    "jpg", "jpeg", "png", "gif", "webp", "heic" -> Color(0xFF3E9BFF)
    "mp4", "mov", "mkv", "avi" -> Color(0xFF8E6BFF)
    "zip", "rar", "7z" -> Color(0xFFF5A524)
    "doc", "docx", "txt", "md" -> Color(0xFF3478F6)
    "xls", "xlsx", "csv" -> Color(0xFF1FA463)
    "mp3", "wav", "flac" -> Color(0xFFE5489D)
    "apk" -> Color(0xFF22B573)
    else -> Color(0xFF8A879A)
}

@Composable
fun FileBadge(name: String, size: Dp = 46.dp) {
    val ext = name.substringAfterLast('.', "").uppercase().take(4)
    Box(
        Modifier.size(size).bubble(RoundedCornerShape(size * 0.24f)),
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.clip(RoundedCornerShape(4.dp)).background(extColor(name)).padding(horizontal = 4.dp, vertical = 2.dp)) {
            Text(ext.ifEmpty { "?" }, color = Color.White, fontSize = (size.value * 0.2f).sp, fontWeight = FontWeight.Bold)
        }
    }
}

/** Piles de miniatures légèrement décalées (feuille de partage). */
@Composable
fun ThumbStack(files: List<Outgoing>) {
    Box(Modifier.size(64.dp)) {
        files.take(3).reversed().forEachIndexed { i, f ->
            val k = files.take(3).size - 1 - i
            Box(Modifier.offset(x = (k * 6).dp, y = (k * -4).dp).graphicsLayer { rotationZ = k * 5f }) {
                FileThumb(f.name, f.uri, 54.dp)
            }
        }
    }
}

/** Petite pastille de statut (point coloré + texte). */
@Composable
fun StatusChip(dot: Color, text: String, modifier: Modifier = Modifier) {
    Row(
        modifier.glass(RoundedCornerShape(50), fill = 0.5f, elevation = 6.dp).padding(horizontal = 12.dp, vertical = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
        Text(text, color = Ink, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}
