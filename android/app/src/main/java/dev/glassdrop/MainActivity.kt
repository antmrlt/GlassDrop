package dev.glassdrop

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsBottomHeight
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Bluetooth
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Inventory2
import androidx.compose.material.icons.outlined.Layers
import androidx.compose.material.icons.outlined.LocationOn
import androidx.compose.material.icons.outlined.Laptop
import androidx.compose.material.icons.outlined.PhoneAndroid
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

class MainActivity : ComponentActivity() {
    private val permissions = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        Engine.start(this)
        Engine.restartBle()
    }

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
        Engine.start(this)
        Shelf.init(this)
        if (intent?.getBooleanExtra("demo", false) == true) Engine.demo(intent.getStringExtra("pc"))
        setContent { Home() }
    }

    override fun onResume() {
        super.onResume()
        Hub.foreground.value = true
        Hub.refreshHistory(this)
        overlayAllowed.value = Settings.canDrawOverlays(this)
        // Android 11 et avant : sans localisation, ni recherche Bluetooth ni réseau temporaire.
        locationOff.value = Build.VERSION.SDK_INT < 31 &&
            getSystemService(android.location.LocationManager::class.java)?.isLocationEnabled == false
    }

    override fun onPause() {
        Hub.foreground.value = false
        super.onPause()
    }
}

private val overlayAllowed = mutableStateOf(true)
private val locationOff = mutableStateOf(false)
private val Title = TextStyle(color = Ink, fontWeight = FontWeight.Bold, letterSpacing = (-0.6).sp)

@Composable
fun Home() {
    val ctx = LocalContext.current
    val island by Hub.island.collectAsState()
    val history by Hub.history.collectAsState()
    val pulse by Hub.pulse.collectAsState()
    val devices by Engine.devices.collectAsState()
    val bleError by Engine.bleError.collectAsState()
    val target by Hub.sendTarget.collectAsState()
    val running = island !is Island.Stopped
    val name = remember { Hub.deviceName(ctx) }
    val shelf by Shelf.items.collectAsState()
    var pickFor by remember { mutableStateOf<Device?>(null) }
    // Sélection : vers l'appareil choisi, ou sur l'étagère si aucun.
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        val files = Engine.describe(uris.filter { it.scheme == "content" && it.authority != Shelf.authority(ctx) })
        val d = pickFor
        if (files.isNotEmpty()) { if (d != null) Engine.send(d, files) else Shelf.add(files) }
        pickFor = null
    }
    // Une fois l'étagère bien arrivée, on la vide.
    var shelfSentTo by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(island) {
        val d = island
        if (shelfSentTo != null && d is Island.Done && !d.incoming) {
            if (d.ok) Shelf.clear()
            shelfSentTo = null
        }
    }
    val nearby = devices.values.sortedWith(compareByDescending<Device> { it.lan != null }.thenByDescending { it.rssi }.thenBy { it.id })

    Box(Modifier.fillMaxSize()) {
        GlassBackground()
        LazyColumn(
            Modifier.fillMaxSize().statusBarsPadding(),
            contentPadding = PaddingValues(horizontal = 18.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            item {
                Box(Modifier.fillMaxWidth().padding(top = 6.dp), contentAlignment = Alignment.TopCenter) { IslandPill(island, pulse) }
            }
            item {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text("GlassDrop", style = Title.copy(fontSize = 34.sp))
                        Text(name, color = InkSoft, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    StatusChip(
                        if (running) Color(0xFF22B573) else Color(0xFF9A97A8),
                        if (running) "Visible" else "Invisible",
                        Modifier.clickable { if (running) ReceiverService.stop(ctx) else ReceiverService.start(ctx) },
                    )
                }
            }
            item {
                Box(Modifier.fillMaxWidth().height(390.dp)) {
                    Radar(
                        me = name,
                        devices = if (running) nearby else emptyList(),
                        stateOf = { bubbleState(it, island, target) },
                        onTap = { d ->
                            if (target == null || island is Island.Ready || island is Island.Done) {
                                if (shelf.isNotEmpty()) {
                                    shelfSentTo = d.id
                                    Engine.send(d, Shelf.outgoing())
                                } else {
                                    pickFor = d
                                    picker.launch(arrayOf("*/*"))
                                }
                            }
                        },
                        modifier = Modifier.fillMaxSize().padding(10.dp),
                    )
                }
            }
            item {
                Box(Modifier.fillMaxWidth().padding(top = 0.dp), contentAlignment = Alignment.Center) {
                    Text(
                        when {
                            !running -> "Vous êtes invisible. Touchez « Invisible » pour réapparaître."
                            nearby.isEmpty() -> "Recherche des appareils à proximité…"
                            shelf.isNotEmpty() -> "Touchez un appareil pour lui envoyer l'étagère"
                            else -> "Touchez un appareil pour lui envoyer des fichiers"
                        },
                        color = InkSoft, fontSize = 13.sp,
                    )
                }
            }
            if (locationOff.value) item {
                Banner(Icons.Outlined.LocationOn, "Localisation désactivée", "Sur ce téléphone, elle est nécessaire pour trouver les appareils et s'y connecter.", "Activer") {
                    ctx.startActivity(Intent(Settings.ACTION_LOCATION_SOURCE_SETTINGS))
                }
            }
            if (bleError != null) item {
                Banner(Icons.Outlined.Bluetooth, "Bluetooth désactivé", "Allumez-le pour trouver les appareils hors de votre Wi-Fi.", "Réglages") {
                    ctx.startActivity(Intent(Settings.ACTION_BLUETOOTH_SETTINGS))
                }
            }
            if (!overlayAllowed.value) item {
                Banner(Icons.Outlined.Layers, "Demandes par-dessus vos apps", "Voyez et acceptez un envoi sans ouvrir GlassDrop.", "Activer") {
                    ctx.startActivity(Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, Uri.parse("package:${ctx.packageName}")))
                }
            }
            item {
                ShelfSection(shelf, onAdd = { pickFor = null; picker.launch(arrayOf("*/*")) })
            }
            item {
                Row(verticalAlignment = Alignment.Bottom, modifier = Modifier.padding(top = 6.dp)) {
                    Text("Reçus", style = Title.copy(fontSize = 22.sp))
                    Spacer(Modifier.width(8.dp))
                    if (history.isNotEmpty()) Text("${history.size}", color = InkSoft, fontSize = 15.sp, modifier = Modifier.padding(bottom = 2.dp))
                }
            }
            if (history.isEmpty()) item {
                Column(Modifier.fillMaxWidth().glass(RoundedCornerShape(24.dp), fill = 0.36f).padding(20.dp)) {
                    Text("Rien reçu pour l'instant", color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
                    Spacer(Modifier.height(4.dp))
                    Text("Depuis un PC, glissez un fichier vers le haut de l'écran.", color = InkSoft, fontSize = 14.sp)
                }
            }
            items(history, key = { it.uri.toString() }) { f -> FileRow(f) }
            item { Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars).height(24.dp)) }
        }
    }
}

@Composable
private fun Banner(icon: ImageVector, title: String, text: String, action: String, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().glass(RoundedCornerShape(24.dp), fill = 0.45f).clickable(onClick = onClick).padding(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(42.dp).bubble(CircleShape), contentAlignment = Alignment.Center) {
            Icon(icon, null, tint = Ink, modifier = Modifier.size(22.dp))
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(title, color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            Text(text, color = InkSoft, fontSize = 13.sp, lineHeight = 17.sp)
        }
        Spacer(Modifier.width(8.dp))
        Box(Modifier.clip(RoundedCornerShape(50)).background(Ink).padding(horizontal = 14.dp, vertical = 8.dp)) {
            Text(action, color = Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
        }
    }
}

// ------------------------------------------------------------------ îlot

@Composable
fun IslandPill(island: Island, pulse: Int) {
    val (w, h) = when (island) {
        Island.Stopped, Island.Ready -> 176 to 40
        is Island.Receiving, is Island.Sending -> 340 to 74
        is Island.Waiting -> 290 to 50
        is Island.Asking -> 350 to 128
        is Island.Done -> 310 to 52
    }
    val spec = spring<androidx.compose.ui.unit.Dp>(dampingRatio = 0.6f, stiffness = 320f)
    val aw by animateDpAsState(w.dp, spec, label = "largeur")
    val ah by animateDpAsState(h.dp, spec, label = "hauteur")
    val ripple = remember { Animatable(1f) }
    LaunchedEffect(pulse) {
        if (pulse > 0) { ripple.snapTo(0f); ripple.animateTo(1f, tween(900, easing = FastOutSlowInEasing)) }
    }
    Box(Modifier.size(370.dp, ah + 18.dp), contentAlignment = Alignment.TopCenter) {
        Canvas(Modifier.size(aw, ah)) {
            val t = ripple.value
            if (t < 1f) {
                val k = 1f + 0.3f * t
                val sw = size.width * k; val sh = size.height * k
                drawRoundRect(
                    Accent.copy(alpha = 0.8f * (1f - t)), Offset((size.width - sw) / 2, (size.height - sh) / 2), Size(sw, sh),
                    CornerRadius(sh / 2), style = Stroke(2.dp.toPx()),
                )
            }
        }
        Box(Modifier.size(aw, ah).glass(RoundedCornerShape(50), fill = 0.5f), contentAlignment = Alignment.Center) {
            AnimatedContent(
                targetState = island, contentKey = { it::class },
                transitionSpec = { (fadeIn(tween(220, 90)) + scaleIn(tween(260, 90), initialScale = 0.94f)) togetherWith fadeOut(tween(100)) },
                label = "contenu",
            ) { s -> IslandContent(s) }
        }
    }
}

@Composable
fun IslandContent(s: Island, card: Color = Surface, onOpen: ((Uri) -> Unit)? = null) {
    when (s) {
        Island.Stopped -> StatusLine(Color(0xFF9A97A8), "Invisible")
        Island.Ready -> StatusLine(Color(0xFF22B573), "Prêt")
        is Island.Waiting -> StatusLine(Accent, "En attente de ${s.to}…")
        is Island.Receiving -> Progress(s.name, s.received, s.size, s.index, s.total, "De ${s.from}")
        is Island.Sending -> Progress(s.name, s.sent, s.size, s.index, s.total, "Vers ${s.to}")
        is Island.Asking -> AskContent(s, card)
        is Island.Done -> Row(Modifier.width(280.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(if (s.ok) Icons.Outlined.Check else Icons.Outlined.Close, null, tint = Ink, modifier = Modifier.size(20.dp))
            Spacer(Modifier.width(8.dp))
            Text(
                if (s.ok) s.message else "Échec · ${s.message}", color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 14.sp,
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
            )
            val u = s.uri
            if (onOpen != null && u != null && s.ok) {
                Box(Modifier.clip(RoundedCornerShape(50)).background(Ink).clickable { onOpen(u) }.padding(horizontal = 12.dp, vertical = 6.dp)) {
                    Text("Ouvrir", color = Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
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
        Text(text, color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
fun AskContent(s: Island.Asking, card: Color = Surface) {
    Column(Modifier.width(318.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(40.dp).bubble(CircleShape), contentAlignment = Alignment.Center) {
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
                Modifier.weight(1f).height(40.dp).clip(RoundedCornerShape(50))
                    .background(if (card == Color.White) Surface else Color.White).clickable { Engine.decide(false) },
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
private fun Progress(name: String, done: Long, size: Long, index: Int, total: Int, who: String) {
    val p = if (size > 0) done.toFloat() / size else 0f
    Row(Modifier.width(304.dp), verticalAlignment = Alignment.CenterVertically) {
        FileBadge(name, 36.dp)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(name, color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                Text((if (total > 1) "${index + 1}/$total · " else "") + "${(p * 100).toInt()} %", color = InkSoft, fontSize = 13.sp)
            }
            Text(who, color = InkSoft, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.height(5.dp))
            Box(Modifier.fillMaxWidth().height(5.dp).clip(CircleShape).background(Ink.copy(alpha = 0.11f))) {
                Box(Modifier.fillMaxWidth(p.coerceIn(0.03f, 1f)).height(5.dp).clip(CircleShape).background(Ink))
            }
        }
    }
}

// ------------------------------------------------------------------ étagère

@Composable
private fun ShelfSection(items: List<ShelfItem>, onAdd: () -> Unit) {
    val ctx = LocalContext.current
    Column(Modifier.fillMaxWidth().glass(RoundedCornerShape(24.dp)).padding(vertical = 16.dp)) {
        Row(Modifier.padding(horizontal = 18.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Outlined.Inventory2, null, tint = Ink, modifier = Modifier.size(20.dp))
            Spacer(Modifier.width(8.dp))
            Text("Étagère", color = Ink, fontWeight = FontWeight.Bold, fontSize = 17.sp)
            if (items.isNotEmpty()) {
                Spacer(Modifier.width(6.dp))
                Text("${items.size}", color = InkSoft, fontSize = 15.sp)
            }
            Spacer(Modifier.weight(1f))
            if (items.isNotEmpty()) {
                Text("Vider", color = InkSoft, fontWeight = FontWeight.SemiBold, fontSize = 14.sp,
                    modifier = Modifier.clip(RoundedCornerShape(50)).clickable { Shelf.clear() }.padding(horizontal = 10.dp, vertical = 6.dp))
            }
            Row(
                Modifier.clip(RoundedCornerShape(50)).background(Color.White).clickable(onClick = onAdd).padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Outlined.Add, null, tint = Ink, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(4.dp))
                Text("Ajouter", color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
            }
        }
        if (items.isEmpty()) {
            Text(
                "Gardez des fichiers ici, même sans appareil à proximité, puis touchez un appareil pour tout envoyer.",
                color = InkSoft, fontSize = 13.sp, lineHeight = 18.sp, modifier = Modifier.padding(start = 18.dp, end = 18.dp, top = 8.dp),
            )
        } else {
            Spacer(Modifier.height(12.dp))
            LazyRow(contentPadding = PaddingValues(horizontal = 14.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                items(items, key = { it.file.path }) { f ->
                    Column(Modifier.width(76.dp).clickable { Shelf.share(ctx, f) }, horizontalAlignment = Alignment.CenterHorizontally) {
                        Box {
                            Box(Modifier.padding(6.dp)) { FileBadge(f.name, 56.dp) }
                            Box(
                                Modifier.align(Alignment.TopEnd).size(22.dp).bubble(CircleShape).clickable { Shelf.remove(f) },
                                contentAlignment = Alignment.Center,
                            ) { Icon(Icons.Outlined.Close, "Retirer", tint = InkSoft, modifier = Modifier.size(13.dp)) }
                        }
                        Text(f.name, color = Ink, fontSize = 12.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(Formatter.formatShortFileSize(ctx, f.size), color = InkSoft, fontSize = 11.sp)
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ fichiers reçus

@Composable
private fun FileRow(f: ReceivedFile) = Column {
    val ctx = LocalContext.current
    Box(Modifier.fillMaxWidth().height(1.dp).background(Line))
    Row(
        Modifier.fillMaxWidth().clickable { openFile(ctx, f.uri, f.mime) }.padding(top = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        FileThumb(f.name, if (f.mime?.startsWith("image/") == true || f.mime?.startsWith("video/") == true) f.uri else null)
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

fun openFile(ctx: android.content.Context, uri: Uri, mime: String?) {
    val i = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime ?: ctx.contentResolver.getType(uri))
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
    runCatching { ctx.startActivity(Intent.createChooser(i, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
}
