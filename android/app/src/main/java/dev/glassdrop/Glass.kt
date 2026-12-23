package dev.glassdrop

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

val Ink = Color(0xFF14141A)
val InkSoft = Color(0xFF4A4858)
val Ground = Color(0xFFFFFFFF)
/** Surface grise des cartes, pastilles et boutons secondaires. */
val Surface = Color(0xFFF2F2F5)
/** Traits fins : anneaux du radar, contours, séparateurs. */
val Line = Color(0xFFE4E4EA)

/**
 * Surface plate : fond uni, ni ombre ni reflet. `fill` et `elevation` restent
 * pour la compatibilité des appels ; une valeur `fill` > 0.9 donne du blanc
 * (popups et feuille de partage posés sur une autre app).
 */
@Suppress("UNUSED_PARAMETER")
fun Modifier.glass(shape: Shape, fill: Float = 0.42f, elevation: Dp = 0.dp): Modifier =
    this.clip(shape).background(if (fill > 0.9f) Color.White else Surface)

/** Bulle blanche cerclée d'un trait fin (appareils, icônes). */
fun Modifier.bubble(shape: Shape): Modifier = this.clip(shape).background(Color.White).border(1.dp, Line, shape)

/** Fond de l'app : blanc uni. */
@Composable
fun GlassBackground(modifier: Modifier = Modifier) {
    androidx.compose.foundation.layout.Box(modifier.fillMaxSize().background(Ground))
}
