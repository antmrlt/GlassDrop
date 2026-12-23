package dev.glassdrop

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.spring
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Inventory2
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

/**
 * "Partager › GlassDrop" depuis n'importe quelle app : une feuille de verre
 * s'ouvre par-dessus l'app, sans quitter ce qu'on faisait.
 */
class ShareActivity : ComponentActivity() {
    private var files by mutableStateOf<List<Outgoing>>(emptyList())

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // Floute l'app en dessous quand l'appareil le permet (Android 12+).
        if (Build.VERSION.SDK_INT >= 31 && windowManager.isCrossWindowBlurEnabled) {
            window.addFlags(WindowManager.LayoutParams.FLAG_BLUR_BEHIND)
            window.attributes = window.attributes.apply { blurBehindRadius = 48 }
        }
        ReceiverService.start(this)
        Engine.start(this)
        Shelf.init(this)
        if (intent?.getBooleanExtra("demo", false) == true) Engine.demo(intent.getStringExtra("pc"))
        files = read(intent)
        if (files.isEmpty()) { finish(); return }
        setContent { ShareSheet(files) { finish() } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        read(intent).takeIf { it.isNotEmpty() }?.let { files = it }
    }

    private fun read(i: Intent?): List<Outgoing> {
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
        // Uniquement des content:// d'autres apps : un file:// ou notre propre
        // fournisseur pourraient désigner les fichiers privés de GlassDrop.
        return Engine.describe(uris.filter { it.scheme == "content" && it.authority != Shelf.authority(this) }.take(MAX_FILES))
    }
}

@Composable
private fun ShareSheet(files: List<Outgoing>, close: () -> Unit) {
    val ctx = LocalContext.current
    val island by Hub.island.collectAsState()
    val target by Hub.sendTarget.collectAsState()
    val devices by Engine.devices.collectAsState()
    var shown by remember { mutableStateOf(false) }
    var sentTo by remember { mutableStateOf<String?>(null) }
    // null : pas encore ; -1 : copie en cours ; n : n fichiers gardés.
    var kept by remember { mutableStateOf<Int?>(null) }
    val nearby = devices.values.sortedWith(compareByDescending<Device> { it.lan != null }.thenByDescending { it.rssi }.thenBy { it.id })
    LaunchedEffect(Unit) { shown = true }

    // Après un envoi réussi, la feuille se referme toute seule.
    LaunchedEffect(island, sentTo) {
        val d = island
        if (sentTo != null && d is Island.Done && !d.incoming && d.ok) {
            delay(1400)
            shown = false
            delay(300)
            close()
        }
    }
    fun dismiss() { shown = false }
    LaunchedEffect(kept) { if ((kept ?: -1) >= 0) { delay(1100); shown = false } }
    LaunchedEffect(shown) { if (!shown) { delay(300); close() } }

    Box(
        Modifier.fillMaxSize().background(Color(0x33140F28))
            .clickable(remember { MutableInteractionSource() }, null) { dismiss() },
        contentAlignment = Alignment.BottomCenter,
    ) {
        AnimatedVisibility(
            shown,
            enter = slideInVertically(spring(dampingRatio = 0.78f, stiffness = 380f)) { it } + fadeIn(),
            exit = slideOutVertically { it } + fadeOut(),
        ) {
            Column(
                Modifier
                    .fillMaxWidth()
                    .padding(10.dp)
                    .navigationBarsPadding()
                    .glass(RoundedCornerShape(34.dp), fill = 1f)
                    .clickable(remember { MutableInteractionSource() }, null) {}
                    .padding(top = 10.dp, bottom = 22.dp),
            ) {
                Box(Modifier.align(Alignment.CenterHorizontally).size(40.dp, 5.dp).clip(CircleShape).background(Ink.copy(alpha = 0.16f)))
                Spacer(Modifier.height(14.dp))
                Row(Modifier.padding(horizontal = 20.dp), verticalAlignment = Alignment.CenterVertically) {
                    ThumbStack(files)
                    Spacer(Modifier.width(14.dp))
                    Column(Modifier.weight(1f)) {
                        Text(
                            if (files.size == 1) files[0].name else "${files.size} fichiers",
                            color = Ink, fontWeight = FontWeight.Bold, fontSize = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            android.text.format.Formatter.formatShortFileSize(ctx, files.sumOf { it.size }) + " · GlassDrop",
                            color = InkSoft, fontSize = 13.sp,
                        )
                    }
                    Box(
                        Modifier.size(34.dp).glass(CircleShape, fill = 0.6f, elevation = 2.dp).clickable { dismiss() },
                        contentAlignment = Alignment.Center,
                    ) { Icon(Icons.Outlined.Close, "Fermer", tint = Ink, modifier = Modifier.size(18.dp)) }
                }
                Spacer(Modifier.height(18.dp))
                Box(Modifier.fillMaxWidth().padding(horizontal = 20.dp).height(1.dp).background(Ink.copy(alpha = 0.08f)))
                Spacer(Modifier.height(14.dp))
                Text("Envoyer à", color = InkSoft, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 20.dp))
                Spacer(Modifier.height(10.dp))
                if (nearby.isEmpty()) {
                    Row(Modifier.fillMaxWidth().height(118.dp).padding(horizontal = 20.dp), verticalAlignment = Alignment.CenterVertically) {
                        Ripples(Modifier.size(84.dp))
                        Spacer(Modifier.width(14.dp))
                        Column {
                            Text("Recherche…", color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
                            Text("Ouvrez GlassDrop sur l'autre appareil, ou gardez les fichiers sur l'étagère.", color = InkSoft, fontSize = 13.sp)
                        }
                    }
                } else {
                    LazyRow(contentPadding = PaddingValues(horizontal = 14.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        items(nearby, key = { it.id }) { d ->
                            val busy = target != null && island !is Island.Ready && island !is Island.Done
                            DeviceBubble(d, bubbleState(d, island, target), size = 64.dp) {
                                if (!busy) { sentTo = d.id; Engine.send(d, files) }
                            }
                        }
                    }
                }
                Spacer(Modifier.height(16.dp))
                Row(
                    Modifier.padding(horizontal = 20.dp).fillMaxWidth().height(48.dp).clip(RoundedCornerShape(50)).background(Surface)
                        .clickable(enabled = kept == null) { kept = -1; Shelf.add(files) { n -> kept = n } },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.Center,
                ) {
                    Icon(if ((kept ?: -1) >= 0) Icons.Outlined.Check else Icons.Outlined.Inventory2, null, tint = Ink, modifier = Modifier.size(20.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(
                        when (val k = kept) {
                            null -> "Garder sur l'étagère"
                            -1 -> "Copie…"
                            0 -> "Impossible de garder ces fichiers"
                            else -> if (k == 1) "Gardé sur l'étagère" else "$k fichiers gardés sur l'étagère"
                        },
                        color = Ink, fontWeight = FontWeight.SemiBold, fontSize = 15.sp,
                    )
                }
            }
        }
    }
}
