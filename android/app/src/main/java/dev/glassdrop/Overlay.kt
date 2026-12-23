package dev.glassdrop

import android.content.Context
import android.graphics.PixelFormat
import android.os.Build
import android.provider.Settings
import android.view.Gravity
import android.view.WindowManager
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.setViewTreeLifecycleOwner
import androidx.savedstate.SavedStateRegistry
import androidx.savedstate.SavedStateRegistryController
import androidx.savedstate.SavedStateRegistryOwner
import androidx.savedstate.setViewTreeSavedStateRegistryOwner

/**
 * Popup de réception par-dessus les autres apps : "X veut vous envoyer…",
 * puis la progression, puis "Reçu · Ouvrir". Elle n'apparaît que si
 * GlassDrop n'est pas déjà à l'écran et si l'utilisateur l'a autorisée.
 */
class Overlay(private val ctx: Context) {
    private val wm = ctx.getSystemService(WindowManager::class.java)
    private var view: ComposeView? = null
    private var owner: Owner? = null
    private var current by mutableStateOf<Island?>(null)
    private var visible by mutableStateOf(false)
    private val main = android.os.Handler(android.os.Looper.getMainLooper())
    private val removeLater = Runnable { detach() }

    /** À appeler à chaque changement d'état (fil principal). */
    fun update(island: Island, foreground: Boolean) {
        val wanted = !foreground && Settings.canDrawOverlays(ctx) && when (island) {
            is Island.Asking, is Island.Receiving -> true
            is Island.Done -> island.incoming
            else -> false
        }
        if (wanted) {
            main.removeCallbacks(removeLater)
            current = island
            attach()
            visible = true
        } else if (view != null) {
            visible = false
            main.removeCallbacks(removeLater)
            main.postDelayed(removeLater, 450)
        }
    }

    private fun attach() {
        if (view != null) return
        val o = Owner().also { it.start() }
        val v = ComposeView(ctx).apply {
            setViewTreeLifecycleOwner(o)
            setViewTreeSavedStateRegistryOwner(o)
            setContent { Card() }
        }
        val type = if (Build.VERSION.SDK_INT >= 26) WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY else @Suppress("DEPRECATION") WindowManager.LayoutParams.TYPE_PHONE
        val lp = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.WRAP_CONTENT, type,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply { gravity = Gravity.TOP }
        runCatching { wm.addView(v, lp) }.onFailure { o.stop(); return }
        view = v
        owner = o
    }

    private fun detach() {
        view?.let { runCatching { wm.removeView(it) } }
        owner?.stop()
        view = null
        owner = null
    }

    @androidx.compose.runtime.Composable
    private fun Card() {
        AnimatedVisibility(
            visible,
            enter = slideInVertically(spring(dampingRatio = 0.7f, stiffness = 380f)) { -it } + fadeIn(),
            exit = slideOutVertically(tween(260)) { -it } + fadeOut(tween(200)),
        ) {
            Box(Modifier.fillMaxWidth().statusBarsPadding().padding(horizontal = 10.dp, vertical = 8.dp), contentAlignment = Alignment.TopCenter) {
                Box(
                    Modifier.glass(RoundedCornerShape(30.dp), fill = 0.97f, elevation = 18.dp).padding(horizontal = 16.dp, vertical = 14.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    val s = current
                    if (s != null) {
                        AnimatedContent(
                            s, contentKey = { it::class },
                            transitionSpec = { fadeIn(tween(200, 80)) togetherWith fadeOut(tween(90)) },
                            label = "popup",
                        ) { st -> IslandContent(st, card = Color.White) { uri -> openFile(ctx, uri, null) } }
                    }
                }
            }
        }
    }

    /** Cycle de vie minimal pour une vue Compose hors activité. */
    private class Owner : SavedStateRegistryOwner {
        private val registry = LifecycleRegistry(this)
        private val saved = SavedStateRegistryController.create(this)
        override val lifecycle: Lifecycle get() = registry
        override val savedStateRegistry: SavedStateRegistry get() = saved.savedStateRegistry
        fun start() {
            saved.performRestore(null)
            registry.currentState = Lifecycle.State.RESUMED
        }
        fun stop() {
            registry.currentState = Lifecycle.State.DESTROYED
        }
    }
}
