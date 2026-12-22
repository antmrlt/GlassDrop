package dev.glassdrop

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.net.Uri
import android.os.Bundle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.material.icons.outlined.Laptop
import androidx.compose.material3.Button
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.flow.MutableStateFlow
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.PhoneAndroid
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Fichiers reçus par "Partager > GlassDrop", en attente d'un destinataire. */
val PendingShare = MutableStateFlow<List<Outgoing>>(emptyList())

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val wanted = buildList {
            if (Build.VERSION.SDK_INT >= 33) { add(Manifest.permission.POST_NOTIFICATIONS); add(Manifest.permission.NEARBY_WIFI_DEVICES) }
            if (Build.VERSION.SDK_INT >= 31) {
                add(Manifest.permission.BLUETOOTH_SCAN); add(Manifest.permission.BLUETOOTH_ADVERTISE); add(Manifest.permission.BLUETOOTH_CONNECT)
            }
            if (Build.VERSION.SDK_INT <= 32) add(Manifest.permission.ACCESS_FINE_LOCATION)
        }.filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
        if (wanted.isNotEmpty()) permissions.launch(wanted.toTypedArray())
        ReceiverService.start(this)
        handleShare(intent)
        setContent { Home() }
    }

    private val permissions = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        Engine.start(this)
        Engine.restartBle()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleShare(intent)
    }

    private fun handleShare(i: Intent?) {
        Engine.start(this)
        val uris: List<Uri> = when (i?.action) {
            Intent.ACTION_SEND -> listOfNotNull(
                if (Build.VERSION.SDK_INT >= 33) i.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                else @Suppress("DEPRECATION") i.getParcelableExtra(Intent.EXTRA_STREAM),
            )
            Intent.ACTION_SEND_MULTIPLE ->
                (if (Build.VERSION.SDK_INT >= 33) i.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                else @Suppress("DEPRECATION") i.getParcelableArrayListExtra(Intent.EXTRA_STREAM)) ?: emptyList()
            else -> emptyList()
        }
        // Uniquement des content:// : un file:// partagé par une autre app pourrait
        // désigner les fichiers privés de GlassDrop.
        val safe = uris.filter { it.scheme == "content" && it.authority != "$packageName.provider" }
        if (safe.isNotEmpty()) PendingShare.value = Engine.describe(safe)
    }

    override fun onResume() {
        super.onResume()
        Hub.refreshHistory(this)
    }
}

private val Title = TextStyle(color = Ink, fontWeight = FontWeight.Bold, letterSpacing = (-0.5).sp)

@Composable
fun Home() {
    val ctx = LocalContext.current
    val island by Hub.island.collectAsState()
    val history by Hub.history.collectAsState()
    val pulse by Hub.pulse.collectAsState()
    val running = island !is Island.Stopped
    val name = remember { Hub.deviceName(ctx) }
    val ip = remember(running) { Hub.localIp() }
    val devices by Engine.devices.collectAsState()
    val bleError by Engine.bleError.collectAsState()
    val share by PendingShare.collectAsState()
    var pickFor by remember { mutableStateOf<Device?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        val d = pickFor
        if (d != null && uris.isNotEmpty()) Engine.send(d, Engine.describe(uris.filter { it.scheme == "content" }))
        pickFor = null
    }
    val nearby = devices.values.sortedWith(compareByDescending<Device> { it.lan != null }.thenByDescending { it.rssi })

    Box(Modifier.fillMaxSize()) {
        GlassBackground()
        Column(
            Modifier
                .fillMaxSize()
                .statusBarsPadding()
                .navigationBarsPadding()
                .padding(horizontal = 20.dp),
        ) {
            Box(Modifier.fillMaxWidth().padding(top = 8.dp), contentAlignment = Alignment.TopCenter) {
                IslandPill(island, pulse)
            }
            Spacer(Modifier.height(26.dp))
            Text("GlassDrop", style = Title.copy(fontSize = 40.sp))
            Spacer(Modifier.height(6.dp))
            Text(
                if (share.isEmpty()) "Échangez des fichiers avec les PC et téléphones à proximité, même sans Wi-Fi commun."
                else "Choisissez à qui envoyer ${if (share.size > 1) "${share.size} fichiers" else share[0].name}.",
                color = InkSoft, fontSize = 15.sp, lineHeight = 21.sp,
            )
            Spacer(Modifier.height(20.dp))
            DeviceCard(name, ip, running, bleError) { on ->
                if (on) ReceiverService.start(ctx) else ReceiverService.stop(ctx)
            }
            Spacer(Modifier.height(22.dp))
            Row(verticalAlignment = Alignment.Bottom) {
                Text("À proximité", style = Title.copy(fontSize = 22.sp))
                Spacer(Modifier.weight(1f))
                if (share.isNotEmpty()) Text("Annuler", color = InkSoft, fontSize = 14.sp, modifier = Modifier.clickable { PendingShare.value = emptyList() })
            }
            Spacer(Modifier.height(12.dp))
            if (nearby.isEmpty()) {
                Text(
                    if (bleError != null) "Allumez le Bluetooth pour trouver les appareils proches." else "Recherche… ouvrez GlassDrop sur l'autre appareil.",
                    color = InkSoft, fontSize = 14.sp,
                )
            } else {
                LazyRow(horizontalArrangement = Arrangement.spacedBy(14.dp), contentPadding = PaddingValues(end = 20.dp)) {
                    items(nearby, key = { it.id }) { d ->
                        NearbyBubble(d, highlight = share.isNotEmpty()) {
                            if (share.isNotEmpty()) {
                                Engine.send(d, share)
                                PendingShare.value = emptyList()
                            } else {
                                pickFor = d
                                picker.launch(arrayOf("*/*"))
                            }
                        }
                    }
                }
            }
            Spacer(Modifier.height(24.dp))
            Row(verticalAlignment = Alignment.Bottom) {
                Text("Reçus", style = Title.copy(fontSize = 22.sp))
                Spacer(Modifier.width(8.dp))
                if (history.isNotEmpty()) Text("${history.size}", color = InkSoft, fontSize = 15.sp, modifier = Modifier.padding(bottom = 2.dp))
            }
            Spacer(Modifier.height(12.dp))
            if (history.isEmpty()) {
                Column(
                    Modifier.fillMaxWidth().glass(RoundedCornerShape(24.dp)).padding(20.dp),
                ) {
                    Text("Rien reçu pour l'instant", color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
                    Spacer(Modifier.height(4.dp))
                    Text("Depuis un PC, glissez un fichier vers le haut de l'écran.", color = InkSoft, fontSize = 14.sp)
                }
            } else {
                LazyColumn(
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    contentPadding = PaddingValues(bottom = 24.dp),
                ) {
                    items(history, key = { it.uri.toString() }) { f -> FileRow(f) }
                }
            }
        }
    }
}

@Composable
fun IslandPill(island: Island, pulse: Int) {
    val (w, h) = when (island) {
        Island.Stopped -> 200 to 44
        Island.Ready -> 196 to 44
        is Island.Receiving, is Island.Sending -> 340 to 76
        is Island.Waiting -> 300 to 54
        is Island.Asking -> 350 to 128
        is Island.Done -> 300 to 54
    }
    val spec = spring<androidx.compose.ui.unit.Dp>(dampingRatio = 0.6f, stiffness = 320f)
    val aw by animateDpAsState(w.dp, spec, label = "largeur")
    val ah by animateDpAsState(h.dp, spec, label = "hauteur")

    // Onde lumineuse au début de chaque réception, comme au dépôt sur le PC.
    val ripple = remember { Animatable(1f) }
    LaunchedEffect(pulse) {
        if (pulse > 0) {
            ripple.snapTo(0f)
            ripple.animateTo(1f, tween(900, easing = FastOutSlowInEasing))
        }
    }

    Box(Modifier.size(370.dp, if (island is Island.Asking) 140.dp else 96.dp), contentAlignment = Alignment.TopCenter) {
        Canvas(Modifier.size(340.dp, 76.dp)) {
            val t = ripple.value
            if (t < 1f) {
                val k = 1f + 0.3f * t
                val sw = size.width * k
                val sh = size.height * k
                drawRoundRect(
                    color = Color.White.copy(alpha = 0.9f * (1f - t)),
                    topLeft = Offset((size.width - sw) / 2, (size.height - sh) / 2),
                    size = Size(sw, sh),
                    cornerRadius = CornerRadius(sh / 2),
                    style = Stroke(width = 2.dp.toPx()),
                )
            }
        }
        Box(Modifier.size(aw, ah).glass(RoundedCornerShape(50)), contentAlignment = Alignment.Center) {
            AnimatedContent(
                targetState = island,
                contentKey = { it::class },
                transitionSpec = { (fadeIn(tween(220, 90)) + scaleIn(tween(260, 90), initialScale = 0.94f)) togetherWith fadeOut(tween(100)) },
                label = "contenu",
            ) { s ->
                when (s) {
                    Island.Stopped -> StatusLine(Color(0xFF9A97A8), "Réception en pause")
                    Island.Ready -> StatusLine(Color(0xFF22B573), "Prêt à recevoir")
                    is Island.Receiving -> Progress(s.name, s.received, s.size, s.index, s.total)
                    is Island.Sending -> Progress(s.name, s.sent, s.size, s.index, s.total)
                    is Island.Waiting -> StatusLine(Color(0xFF3B6CF6), "En attente de ${s.to}…")
                    is Island.Asking -> AskContent(s)
                    is Island.Done -> Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(if (s.ok) Icons.Outlined.Check else Icons.Outlined.Close, null, tint = Ink, modifier = Modifier.size(20.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(
                            if (s.ok) "Reçu · ${s.name}" else "Échec · ${s.message}",
                            color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 14.sp,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.width(220.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun StatusLine(dot: Color, text: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
        Spacer(Modifier.width(8.dp))
        Text(text, color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
    }
}

@Composable
private fun AskContent(s: Island.Asking) {
    Column(Modifier.width(318.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(40.dp).glass(CircleShape, fill = 0.55f, elevation = 4.dp), contentAlignment = Alignment.Center) {
                Icon(if (s.phone) Icons.Outlined.PhoneAndroid else Icons.Outlined.Laptop, null, tint = Ink, modifier = Modifier.size(22.dp))
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text("${s.from} veut vous envoyer", color = Ink, fontWeight = FontWeight.Bold, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(s.summary, color = InkSoft, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        Spacer(Modifier.height(12.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(
                Modifier.weight(1f).height(40.dp).glass(RoundedCornerShape(50), fill = 0.5f, elevation = 4.dp).clickable { Engine.decide(false) },
                contentAlignment = Alignment.Center,
            ) { Text("Refuser", color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 14.sp) }
            Box(
                Modifier.weight(1f).height(40.dp).clip(RoundedCornerShape(50)).background(Ink).clickable { Engine.decide(true) },
                contentAlignment = Alignment.Center,
            ) { Text("Accepter", color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 14.sp) }
        }
    }
}

@Composable
private fun NearbyBubble(d: Device, highlight: Boolean, onClick: () -> Unit) {
    Column(Modifier.width(84.dp).clickable(onClick = onClick), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.size(64.dp)) {
            Box(
                Modifier.size(64.dp).glass(CircleShape, fill = if (highlight) 0.8f else 0.5f, elevation = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Icon(if (d.isPhone) Icons.Outlined.PhoneAndroid else Icons.Outlined.Laptop, null, tint = Ink, modifier = Modifier.size(28.dp))
            }
            if (d.lan == null) Box(Modifier.align(Alignment.TopEnd).padding(4.dp).size(10.dp).clip(CircleShape).background(Color(0xFF3B6CF6)))
        }
        Spacer(Modifier.height(6.dp))
        Text(d.name, color = Ink, fontSize = 13.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun Progress(name: String, done: Long, size: Long, index: Int, total: Int) {
    val p = if (size > 0) done.toFloat() / size else 0f
    Row(Modifier.width(300.dp), verticalAlignment = Alignment.CenterVertically) {
        FileBadge(name, small = true)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(name, color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                Text((if (total > 1) "${index + 1}/$total · " else "") + "${(p * 100).toInt()} %", color = InkSoft, fontSize = 13.sp)
            }
            Spacer(Modifier.height(8.dp))
            Box(Modifier.fillMaxWidth().height(6.dp).clip(CircleShape).background(Ink.copy(alpha = 0.11f))) {
                Box(Modifier.fillMaxWidth(p.coerceIn(0.03f, 1f)).height(6.dp).clip(CircleShape).background(Ink))
            }
        }
    }
}

@Composable
private fun DeviceCard(name: String, ip: String?, running: Boolean, bleError: String?, onToggle: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().glass(RoundedCornerShape(28.dp)).padding(16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(52.dp).glass(CircleShape, fill = 0.55f, elevation = 6.dp), contentAlignment = Alignment.Center) {
            Icon(Icons.Outlined.PhoneAndroid, null, tint = Ink, modifier = Modifier.size(26.dp))
        }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(name, color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.height(2.dp))
            Text(
                when {
                    !running -> "Invisible · réception en pause"
                    bleError != null -> bleError + (if (ip != null) " · visible sur le Wi-Fi" else "")
                    else -> "Visible à proximité" + (if (ip != null) " · Wi-Fi $ip" else "")
                },
                color = InkSoft, fontSize = 13.sp,
            )
        }
        Switch(
            checked = running,
            onCheckedChange = onToggle,
            colors = SwitchDefaults.colors(
                checkedTrackColor = Ink, checkedThumbColor = Color.White,
                uncheckedTrackColor = Color.White.copy(alpha = 0.5f), uncheckedBorderColor = Ink.copy(alpha = 0.25f),
            ),
        )
    }
}

private fun extColor(name: String): Color = when (name.substringAfterLast('.', "").lowercase()) {
    "pdf" -> Color(0xFFE5484D)
    "jpg", "jpeg", "png", "gif", "webp", "heic" -> Color(0xFF3E9BFF)
    "mp4", "mov", "mkv", "avi" -> Color(0xFF8E6BFF)
    "zip", "rar", "7z" -> Color(0xFFF5A524)
    "doc", "docx", "txt", "md" -> Color(0xFF3478F6)
    "xls", "xlsx", "csv" -> Color(0xFF1FA463)
    "mp3", "wav", "flac" -> Color(0xFFE5489D)
    else -> Color(0xFF8A879A)
}

@Composable
private fun FileBadge(name: String, small: Boolean = false) {
    val w = if (small) 28.dp else 38.dp
    val h = if (small) 34.dp else 46.dp
    val ext = name.substringAfterLast('.', "").uppercase().take(4)
    Box(
        Modifier.size(w, h).clip(RoundedCornerShape(if (small) 6.dp else 9.dp)).background(Color.White),
        contentAlignment = Alignment.BottomCenter,
    ) {
        Box(
            Modifier.padding(bottom = if (small) 5.dp else 7.dp).clip(RoundedCornerShape(3.dp)).background(extColor(name))
                .padding(horizontal = 3.dp, vertical = 1.dp),
        ) {
            Text(ext.ifEmpty { "?" }, color = Color.White, fontSize = if (small) 7.sp else 9.sp, fontWeight = FontWeight.Bold)
        }
    }
}

@Composable
private fun FileRow(f: ReceivedFile) {
    val ctx = LocalContext.current
    Row(
        Modifier
            .fillMaxWidth()
            .glass(RoundedCornerShape(22.dp), fill = 0.4f, elevation = 8.dp)
            .clickable {
                val i = Intent(Intent.ACTION_VIEW).setDataAndType(f.uri, f.mime)
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                runCatching { ctx.startActivity(Intent.createChooser(i, f.name)) }
            }
            .padding(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        FileBadge(f.name)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(f.name, color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.height(2.dp))
            Text(
                "${Formatter.formatShortFileSize(ctx, f.size)} · ${DateUtils.getRelativeTimeSpanString(f.addedAt, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS)}",
                color = InkSoft, fontSize = 13.sp,
            )
        }
        Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, null, tint = InkSoft)
    }
}
