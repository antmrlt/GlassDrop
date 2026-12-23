package dev.glassdrop

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.content.FileProvider
import kotlinx.coroutines.flow.MutableStateFlow
import java.io.File

data class ShelfItem(val file: File, val uri: Uri, val name: String, val size: Long)

/**
 * Étagère : des fichiers mis de côté, même sans appareil à proximité, pour les
 * envoyer plus tard. Ils sont copiés dans le stockage privé de l'app (un
 * dossier par fichier pour garder le nom d'origine) : la permission de lecture
 * donnée par l'app d'origine ne dure pas.
 */
object Shelf {
    private lateinit var app: Context
    private val dir by lazy { File(app.filesDir, "shelf").apply { mkdirs() } }
    val items = MutableStateFlow<List<ShelfItem>>(emptyList())

    fun authority(ctx: Context) = "${ctx.packageName}.files"

    fun init(ctx: Context) {
        if (::app.isInitialized) return
        app = ctx.applicationContext
        Thread { reload() }.start()
    }

    private fun reload() {
        items.value = (dir.listFiles() ?: emptyArray())
            .mapNotNull { d -> d.listFiles()?.firstOrNull { it.isFile } }
            .sortedBy { it.lastModified() }
            .map { ShelfItem(it, FileProvider.getUriForFile(app, authority(app), it), it.name, it.length()) }
    }

    /** Copie les fichiers sur l'étagère (en arrière-plan), puis appelle `done` avec le nombre gardé. */
    fun add(files: List<Outgoing>, done: (Int) -> Unit = {}) {
        Thread {
            var n = 0
            for (f in files) {
                if (items.value.size + n >= MAX_SHELF) break
                if (dir.usableSpace < f.size + 200L * 1024 * 1024) break
                val slot = File(dir, "${System.currentTimeMillis()}-${(1000..9999).random()}").apply { mkdirs() }
                val out = File(slot, safeFileName(f.name))
                val ok = runCatching {
                    app.contentResolver.openInputStream(f.uri)!!.use { i -> out.outputStream().use { o -> i.copyTo(o, 64 * 1024) } }
                }.isSuccess
                if (ok) n++ else slot.deleteRecursively()
            }
            reload()
            done(n)
        }.start()
    }

    fun remove(item: ShelfItem) {
        item.file.parentFile?.deleteRecursively()
        Thread { reload() }.start()
    }

    fun clear() {
        dir.listFiles()?.forEach { it.deleteRecursively() }
        items.value = emptyList()
    }

    fun outgoing(): List<Outgoing> = items.value.map { Outgoing(it.uri, it.name, it.size) }

    /** "Partager" vers une autre app (le fichier ne quitte pas l'étagère). */
    fun share(ctx: Context, item: ShelfItem) {
        val type = ctx.contentResolver.getType(item.uri) ?: "application/octet-stream"
        val i = Intent(Intent.ACTION_SEND).setType(type).putExtra(Intent.EXTRA_STREAM, item.uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        runCatching { ctx.startActivity(Intent.createChooser(i, item.name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
    }
}

const val MAX_SHELF = 200
