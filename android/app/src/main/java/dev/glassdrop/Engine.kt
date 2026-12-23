package dev.glassdrop

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import kotlinx.coroutines.flow.MutableStateFlow
import java.io.BufferedInputStream
import java.io.InputStream
import java.io.OutputStream
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.net.URLEncoder
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.SynchronousQueue
import java.util.concurrent.TimeUnit

/** Fichier à envoyer, lu depuis un content:// (partage, sélecteur). */
data class Outgoing(val uri: Uri, val name: String, val size: Long)

/**
 * Moteur de transfert du téléphone : même protocole que l'app Windows.
 * Réception : serveur HTTP (/ask, /upload, /pull) + demandes Bluetooth.
 * Envoi : demande (réseau local ou Bluetooth), puis réseau temporaire si besoin.
 */
object Engine {
    val devices = MutableStateFlow<Map<String, Device>>(emptyMap())
    val bleError = MutableStateFlow<String?>(null)

    private lateinit var ctx: Context
    private var ble: Ble? = null
    private var server: ServerSocket? = null
    private var udp: DatagramSocket? = null
    @Volatile private var running = false
    private var decision: SynchronousQueue<Boolean>? = null
    /** Transfert accepté : seuls ces fichiers, à ces tailles, avec ce jeton, pendant 10 min. */
    private class Incoming(val files: List<Pair<String, Long>>, val from: String, val expires: Long) {
        var count = 0
        var busy = false
    }
    private val incoming = ConcurrentHashMap<String, Incoming>()
    private val asking = java.util.concurrent.atomic.AtomicBoolean(false)
    private val connections = java.util.concurrent.atomic.AtomicInteger(0)
    private const val MAX_CONNECTIONS = 24
    private var hotspot: Hotspot? = null
    var onReceived: (ReceivedFile) -> Unit = {}

    fun start(context: Context) {
        if (running) return
        ctx = context.applicationContext
        running = true
        Thread(::serve, "glassdrop-http").start()
        Thread(::responder, "glassdrop-udp").start()
        Thread(::discoverLoop, "glassdrop-scan").start()
        restartBle()
    }

    /**
     * Debug uniquement : fait apparaître des appareils pour les captures et les
     * tests sur émulateur (le PC hôte est joignable en 10.0.2.2).
     */
    fun demo(pcId: String?) {
        if (!debuggable) return
        Thread {
            repeat(60) {
                seen(Device(pcId ?: "cc070bd8", "PC-Bureau", KIND_PC, lan = "10.0.2.2:$PORT", rssi = -40))
                seen(Device("a1b2c3d4", "Pixel de Léa", KIND_PHONE, bleAddress = "AA:BB:CC:DD:EE:01", rssi = -55))
                seen(Device("b2c3d4e5", "Galaxy S24", KIND_PHONE, bleAddress = "AA:BB:CC:DD:EE:02", rssi = -68))
                seen(Device("c3d4e5f6", "PC du salon", KIND_PC, bleAddress = "AA:BB:CC:DD:EE:03", rssi = -80))
                Thread.sleep(3000)
            }
        }.start()
    }

    fun restartBle() {
        ble?.stop()
        val b = Ble(ctx) { handleRequest(it, viaLan = false) }
        ble = if (b.start()) b else null
        bleError.value = b.error
    }

    fun stop() {
        running = false
        ble?.stop(); ble = null
        runCatching { server?.close() }
        runCatching { udp?.close() }
        hotspot?.close(); hotspot = null
    }

    fun seen(d: Device) {
        val m = devices.value.toMutableMap()
        val old = m[d.id]
        m[d.id] = if (old == null) d else old.copy(
            name = d.name.ifBlank { old.name }, kind = d.kind,
            bleAddress = d.bleAddress ?: old.bleAddress, lan = d.lan ?: old.lan,
            rssi = if (d.bleAddress != null) d.rssi else old.rssi, seen = System.currentTimeMillis(),
        )
        val now = System.currentTimeMillis()
        devices.value = m.filterValues { now - it.seen < 20_000 }
    }

    fun nearby(): List<Device> = devices.value.values.sortedWith(
        compareByDescending<Device> { it.lan != null }.thenByDescending { it.rssi }.thenBy { it.name },
    )

    fun decide(accept: Boolean) {
        decision?.offer(accept)
    }

    private fun set(i: Island) { Hub.island.value = i }

    private fun lanIps(): List<String> = runCatching {
        NetworkInterface.getNetworkInterfaces().toList().filter { it.isUp && !it.isLoopback }
            .flatMap { it.inetAddresses.toList() }.filterIsInstance<Inet4Address>()
            .filter { it.isSiteLocalAddress }.mapNotNull { it.hostAddress }
    }.getOrDefault(emptyList())

    private fun human(n: Long): String = android.text.format.Formatter.formatShortFileSize(ctx, n)

    private fun done(ok: Boolean, name: String, msg: String, incoming: Boolean = false, uri: Uri? = null) {
        if (!ok) android.util.Log.w("GlassDrop", "échec : $msg")
        val d = Island.Done(name, ok, msg, incoming, uri)
        set(d)
        Thread {
            Thread.sleep(if (incoming && ok) 5000 else 2600)
            if (Hub.island.value === d) set(Island.Ready)
            if (!incoming) Hub.sendTarget.compareAndSet(Hub.sendTarget.value, null)
        }.start()
    }

    // ------------------------------------------------------------ réception

    private fun handleRequest(req: Request, viaLan: Boolean): Reply {
        val refuse = Reply(req.token, false)
        if (!req.valid()) return refuse
        // Une seule demande à la fois, jamais pendant un transfert.
        if (Hub.island.value !is Island.Ready && Hub.island.value !is Island.Done) return refuse
        if (!asking.compareAndSet(false, true)) return refuse
        try {
            return handleRequestInner(req.copy(name = cleanName(req.name)), viaLan)
        } finally {
            asking.set(false)
        }
    }

    private fun handleRequestInner(req: Request, viaLan: Boolean): Reply {
        val refuse = Reply(req.token, false)
        val total = req.files.sumOf { it.second }
        val summary = when (req.files.size) {
            0 -> req.text ?: ""
            1 -> "${safeFileName(req.files[0].first)} · ${human(total)}"
            else -> "${req.files.size} fichiers · ${human(total)}"
        }
        val q = SynchronousQueue<Boolean>()
        decision = q
        set(Island.Asking(req.name, req.kind == "phone", summary))
        // Notification seulement si ni l'écran principal ni la popup ne sont visibles.
        if (!Hub.foreground.value && !android.provider.Settings.canDrawOverlays(ctx)) Notifier.ask(ctx, req.name, summary)
        val ok = q.poll(60, TimeUnit.SECONDS) ?: false
        decision = null
        Notifier.clearAsk(ctx)
        if (!ok) {
            set(Island.Ready)
            return refuse
        }
        Hub.pulse.value += 1
        set(Island.Receiving(req.files.firstOrNull()?.first ?: "", 0, req.files.firstOrNull()?.second ?: 0, req.name))
        val host = req.host
        if (host != null) {
            // L'expéditeur (un PC) héberge : on vient chercher les fichiers.
            if (!host.ssid.startsWith("DIRECT-GD-")) { set(Island.Ready); return refuse }
            if (viaLan || reachable(req.lan, host.port) != null) {
                Thread { pullAll(req, host, null) }.start()
                return Reply(req.token, true, null, lanIps())
            }
            val joined = runCatching { Wifi.join(ctx, host, 25) }.getOrNull()
            if (joined != null) {
                Thread { pullAll(req, host, joined) }.start()
                return Reply(req.token, true, null, lanIps())
            }
            // Certains téléphones (Huawei…) n'arrivent pas à rejoindre le réseau
            // du PC : on crée le nôtre, le PC le rejoint et dépose les fichiers.
            incoming.values.removeIf { it.expires < System.currentTimeMillis() }
            incoming[req.token] = Incoming(req.files, req.name, System.currentTimeMillis() + 600_000)
            return try {
                val h = Wifi.host(ctx)
                hotspot = h
                Thread {
                    Thread.sleep(300_000)
                    if (hotspot === h) { h.close(); hotspot = null }
                }.start()
                Reply(req.token, true, h.info.copy(ip = Wifi.hotspotIp() ?: ""), lanIps())
            } catch (e: Exception) {
                incoming.remove(req.token)
                done(false, "", "connexion au PC impossible : ${e.message ?: "point d'accès indisponible"}")
                refuse
            }
        }
        // L'expéditeur va déposer les fichiers : seul ce jeton y est autorisé.
        incoming.values.removeIf { it.expires < System.currentTimeMillis() }
        incoming[req.token] = Incoming(req.files, req.name, System.currentTimeMillis() + 600_000)
        if (viaLan) return Reply(req.token, true, null, lanIps())
        // Expéditeur = téléphone, sans réseau commun : on crée un point d'accès.
        return try {
            val h = Wifi.host(ctx)
            hotspot = h
            Thread {
                Thread.sleep(300_000)
                if (hotspot === h) { h.close(); hotspot = null }
            }.start()
            Reply(req.token, true, h.info, lanIps())
        } catch (e: Exception) {
            incoming.remove(req.token)
            done(false, "", e.message ?: "point d'accès impossible")
            refuse
        }
    }

    private fun reachable(ips: List<String>, port: Int): String? = if (port != PORT) null else ips.take(8).filter { isLocalPeer(it) }.firstOrNull { ip ->
        runCatching { Socket().use { it.connect(InetSocketAddress(ip, port), 900) }; true }.getOrDefault(false)
    }

    private fun pullAll(req: Request, host: HostInfo, pre: Joined?) {
        var joined: Joined? = pre
        try {
            if (!host.ssid.startsWith("DIRECT-GD-")) throw IllegalStateException("réseau temporaire invalide")
            val lanIp = reachable(req.lan, host.port)
            val open: () -> Socket
            val j0 = joined
            if (j0 != null) {
                open = { j0.connect(host.port) }
            } else if (lanIp != null) {
                open = { Socket().apply { connect(InetSocketAddress(lanIp, host.port), 4000) } }
            } else {
                val j = Wifi.join(ctx, host).also { joined = it }
                open = { j.connect(host.port) }
            }
            var last: Uri? = null
            req.files.forEachIndexed { i, _ ->
                open().use { s ->
                    s.soTimeout = 30_000
                    s.getOutputStream().apply {
                        write("GET /pull?token=${req.token}&i=$i HTTP/1.1\r\nHost: glassdrop\r\nConnection: close\r\n\r\n".toByteArray())
                        flush()
                    }
                    val input = BufferedInputStream(s.getInputStream(), 256 * 1024)
                    val status = readLine(input)
                    val h = readHeaders(input)
                    if (!status.contains(" 200 ")) throw IllegalStateException("fichier indisponible")
                    val size = h["content-length"]?.toLongOrNull() ?: throw IllegalStateException("taille manquante")
                    // Jamais plus que ce qui a été accepté.
                    if (size != req.files[i].second) throw IllegalStateException("taille différente de celle annoncée")
                    last = save(req.files[i].first, size, input, req.name, i, req.files.size).uri
                }
            }
            val msg = if (req.files.size > 1) "${req.files.size} fichiers reçus de ${req.name}" else "Reçu de ${req.name}"
            incoming.remove(req.token)
            done(true, req.files.lastOrNull()?.first ?: "", msg, incoming = true, uri = last)
        } catch (e: Exception) {
            incoming.remove(req.token)
            done(false, "", e.message ?: "échec", incoming = true)
        } finally {
            joined?.close()
        }
    }

    /** Écrit un fichier reçu dans Téléchargements/GlassDrop. */
    private fun save(rawName: String, size: Long, input: InputStream, from: String, index: Int, total: Int): ReceivedFile {
        val name = safeFileName(rawName)
        val free = runCatching { android.os.StatFs(Environment.getExternalStorageDirectory().path).availableBytes }.getOrDefault(Long.MAX_VALUE)
        if (size > free - 50L * 1024 * 1024) throw IllegalStateException("Stockage plein")
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, name)
            put(MediaStore.Downloads.MIME_TYPE, mime)
            put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/GlassDrop")
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val resolver = ctx.contentResolver
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: throw IllegalStateException("Stockage indisponible")
        var got = 0L
        try {
            resolver.openOutputStream(uri)!!.use { out ->
                val buf = ByteArray(256 * 1024)
                var last = 0L
                while (got < size) {
                    val n = input.read(buf, 0, minOf(buf.size.toLong(), size - got).toInt())
                    if (n < 0) break
                    out.write(buf, 0, n)
                    got += n
                    val now = System.currentTimeMillis()
                    if (now - last > 60) {
                        last = now
                        set(Island.Receiving(name, got, size, from, index, total))
                    }
                }
            }
            if (got != size) throw IllegalStateException("transfert interrompu")
            resolver.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
        } catch (e: Exception) {
            resolver.delete(uri, null, null)
            throw if (e.message?.contains("ENOSPC") == true) IllegalStateException("Stockage plein") else e
        }
        val f = ReceivedFile(uri, name, size, System.currentTimeMillis(), mime)
        onReceived(f)
        return f
    }

    // ------------------------------------------------------------ envoi

    /** Nom et taille de chaque fichier ; ceux qu'on ne peut pas lire sont écartés. */
    fun describe(uris: List<Uri>): List<Outgoing> = uris.mapNotNull { u ->
        var name = u.lastPathSegment ?: "fichier"
        var size = -1L
        val readable = runCatching { ctx.contentResolver.openAssetFileDescriptor(u, "r")?.use { true } ?: false }.getOrDefault(false)
        if (!readable) return@mapNotNull null
        runCatching {
            ctx.contentResolver.query(u, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    c.getString(0)?.let { name = it }
                    if (!c.isNull(1)) size = c.getLong(1)
                }
            }
        }
        if (size < 0) size = runCatching { ctx.contentResolver.openAssetFileDescriptor(u, "r")?.use { it.length } }.getOrNull() ?: 0
        Outgoing(u, name, size)
    }

    fun send(target: Device, files: List<Outgoing>) {
        if (files.isEmpty()) return
        Hub.sendTarget.value = target.id
        Thread {
            var joined: Joined? = null
            var ownHotspot: Hotspot? = null
            try {
                val req = Request(
                    randomHex(8), Identity.id(ctx), Hub.deviceName(ctx), "phone",
                    files.map { it.name to it.size }, lan = lanIps(),
                )
                set(Island.Waiting(target.name))
                val reply: Reply
                var open: () -> Socket
                if (target.lan != null) {
                    val (ip, port) = target.lan.split(':').let { it[0] to it[1].toInt() }
                    reply = askLan(ip, port, req)
                    open = { Socket().apply { connect(InetSocketAddress(ip, port), 4000) } }
                } else {
                    val b = ble ?: throw IllegalStateException("Bluetooth désactivé")
                    reply = b.sendRequest(target, req)
                    if (reply.ok) {
                        val h = reply.host?.takeIf { it.valid() } ?: throw IllegalStateException("réseau temporaire invalide")
                        val lanIp = reachable(reply.lan, h.port)
                        if (lanIp != null) {
                            open = { Socket().apply { connect(InetSocketAddress(lanIp, h.port), 4000) } }
                        } else {
                            set(Island.Waiting("${target.name} · connexion Wi-Fi"))
                            val j = runCatching { Wifi.join(ctx, h, 25) }.getOrNull()
                            if (j != null) {
                                joined = j
                                waitPort(j, h.port)
                                open = { j.connect(h.port) }
                            } else {
                                // Certains téléphones (Huawei…) ne rejoignent pas le réseau
                                // du PC : on crée le nôtre et le PC vient s'y connecter.
                                val hs = Wifi.host(ctx).also { ownHotspot = it }
                                val ip = Wifi.hotspotIp() ?: throw IllegalStateException("point d'accès sans adresse")
                                val relay = Request(
                                    randomHex(8), req.id, req.name, "phone", req.files,
                                    text = "glassdrop-relay:${req.token}", host = hs.info.copy(ip = ip),
                                )
                                val r2 = b.sendRequest(target, relay, 90_000)
                                if (!r2.ok) throw IllegalStateException("${target.name} n'a pas pu rejoindre ce téléphone")
                                val pcIp = r2.lan.firstOrNull { isLocalPeer(it) } ?: throw IllegalStateException("adresse du PC inconnue")
                                // Le PC vient d'arriver sur notre réseau : on lui laisse le
                                // temps d'être joignable (pare-feu, adresse).
                                val deadline = System.currentTimeMillis() + 15_000
                                var lastErr: Exception? = null
                                while (System.currentTimeMillis() < deadline) {
                                    try { Socket().use { it.connect(InetSocketAddress(pcIp, PORT), 2000) }; lastErr = null; break }
                                    catch (e: Exception) { lastErr = e; Thread.sleep(500) }
                                }
                                if (lastErr != null) throw IllegalStateException("PC injoignable sur le réseau du téléphone (${lastErr.message})")
                                open = { Socket().apply { connect(InetSocketAddress(pcIp, PORT), 6000) } }
                            }
                        }
                    } else open = { throw IllegalStateException() }
                }
                if (!reply.ok) throw IllegalStateException("${target.name} a refusé")
                files.forEachIndexed { i, f -> push(open, req.token, f, target.name, i, files.size) }
                val msg = if (files.size > 1) "${files.size} fichiers envoyés à ${target.name}" else "Envoyé à ${target.name}"
                done(true, files.last().name, msg)
            } catch (e: Exception) {
                done(false, "", e.message ?: "échec")
            } finally {
                Thread.sleep(500)
                joined?.close()
                ownHotspot?.close()
            }
        }.start()
    }

    private fun waitPort(j: Joined, port: Int) {
        val end = System.currentTimeMillis() + 20_000
        while (System.currentTimeMillis() < end) {
            if (runCatching { j.connect(port, 700).close(); true }.getOrDefault(false)) return
            Thread.sleep(400)
        }
        throw IllegalStateException("le réseau temporaire ne répond pas")
    }

    private fun askLan(ip: String, port: Int, req: Request): Reply {
        Socket().use { s ->
            s.connect(InetSocketAddress(ip, port), 3000)
            s.soTimeout = 75_000
            val body = req.json().toByteArray()
            s.getOutputStream().apply {
                write("POST /ask HTTP/1.1\r\nHost: $ip\r\nContent-Type: application/json\r\nContent-Length: ${body.size}\r\nConnection: close\r\n\r\n".toByteArray())
                write(body); flush()
            }
            val input = BufferedInputStream(s.getInputStream())
            val status = readLine(input)
            val h = readHeaders(input)
            if (!status.contains(" 200 ")) throw IllegalStateException("demande refusée")
            val len = h["content-length"]?.toIntOrNull() ?: 0
            if (len !in 0..65536) throw IllegalStateException("réponse trop grande")
            val buf = ByteArray(len)
            var off = 0
            while (off < len) { val n = input.read(buf, off, len - off); if (n < 0) break; off += n }
            return Reply.parse(String(buf, 0, off)) ?: throw IllegalStateException("réponse illisible")
        }
    }

    private fun push(open: () -> Socket, token: String, f: Outgoing, to: String, index: Int, total: Int) {
        open().use { s ->
            s.soTimeout = 30_000
            val out: OutputStream = s.getOutputStream()
            out.write(
                ("POST /upload HTTP/1.1\r\nHost: glassdrop\r\nX-Token: $token\r\nX-Filename: ${URLEncoder.encode(f.name, "UTF-8").replace("+", "%20")}\r\n" +
                    "X-Sender: ${URLEncoder.encode(Hub.deviceName(ctx), "UTF-8").replace("+", "%20")}\r\nContent-Length: ${f.size}\r\nConnection: close\r\n\r\n").toByteArray(),
            )
            var sent = 0L
            var last = 0L
            ctx.contentResolver.openInputStream(f.uri)!!.use { input ->
                val buf = ByteArray(256 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    sent += n
                    val now = System.currentTimeMillis()
                    if (now - last > 60) { last = now; set(Island.Sending(f.name, sent, f.size, to, index, total)) }
                }
            }
            out.flush()
            val status = readLine(BufferedInputStream(s.getInputStream()))
            when {
                status.contains(" 200 ") -> {}
                status.contains(" 507 ") -> throw IllegalStateException("stockage de $to plein")
                else -> throw IllegalStateException("refusé par $to")
            }
        }
    }

    // ------------------------------------------------------------ réseau local

    private fun responder() {
        try {
            val s = DatagramSocket(null).apply { reuseAddress = true; broadcast = true; bind(InetSocketAddress(DISCOVERY_PORT)) }
            udp = s
            val buf = ByteArray(512)
            while (running) {
                val p = DatagramPacket(buf, buf.size)
                s.receive(p)
                val msg = String(p.data, 0, p.length).trim()
                if (!isLocalPeer(p.address.hostAddress ?: "")) continue
                if (msg == "GLASSDROP_DISCOVER") {
                    val r = "GLASSDROP_HERE|${Hub.deviceName(ctx).replace('|', ' ')}|$PORT|${Identity.id(ctx)}|$KIND_PHONE".toByteArray()
                    s.send(DatagramPacket(r, r.size, p.address, p.port))
                } else if (msg.startsWith("GLASSDROP_HERE")) {
                    parseHere(msg, p.address)
                }
            }
        } catch (_: Exception) {
        }
    }

    private fun parseHere(msg: String, from: InetAddress) {
        val p = msg.split('|')
        if (p.size < 3 || p[0] != "GLASSDROP_HERE" || p[2] != PORT.toString() || !isLocalPeer(from.hostAddress ?: "")) return
        val id = p.getOrNull(3)?.takeIf { it.length == 8 && it.all { c -> c.isLetterOrDigit() } } ?: "lan-${from.hostAddress}"
        if (id == Identity.id(ctx)) return
        seen(Device(id, cleanName(p[1]), p.getOrNull(4)?.toIntOrNull() ?: KIND_PC, lan = "${from.hostAddress}:$PORT"))
    }

    private fun discoverLoop() {
        while (running) {
            runCatching {
                DatagramSocket().use { s ->
                    s.broadcast = true
                    s.soTimeout = 250
                    val d = "GLASSDROP_DISCOVER".toByteArray()
                    s.send(DatagramPacket(d, d.size, InetAddress.getByName("255.255.255.255"), DISCOVERY_PORT))
                    val end = System.currentTimeMillis() + 1200
                    val buf = ByteArray(512)
                    while (System.currentTimeMillis() < end) {
                        val p = DatagramPacket(buf, buf.size)
                        try { s.receive(p) } catch (_: Exception) { continue }
                        parseHere(String(p.data, 0, p.length).trim(), p.address)
                    }
                }
            }
            // Oublie les appareils silencieux.
            val now = System.currentTimeMillis()
            devices.value = devices.value.filterValues { now - it.seen < 20_000 }
            Thread.sleep(3000)
        }
    }

    // ------------------------------------------------------------ serveur HTTP

    private fun serve() {
        try {
            val ss = ServerSocket().apply { reuseAddress = true; bind(InetSocketAddress(PORT)) }
            server = ss
            while (running) {
                val c = ss.accept()
                // Pairs du réseau local seulement (la boucle locale est réservée aux tests de debug).
                val peer = c.inetAddress
                val okPeer = isLocalPeer(peer.hostAddress ?: "") || (peer.isLoopbackAddress && debuggable)
                if (!okPeer || connections.get() >= MAX_CONNECTIONS) { runCatching { c.close() }; continue }
                connections.incrementAndGet()
                Thread { try { runCatching { handle(c) } } finally { connections.decrementAndGet() } }.start()
            }
        } catch (_: Exception) {
        }
    }

    private val debuggable by lazy { (ctx.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0 }

    /** Ligne HTTP de 8 Ko au plus. */
    private fun readLine(input: InputStream): String {
        val sb = StringBuilder()
        while (true) {
            val b = input.read()
            if (b < 0 || b == '\n'.code) break
            if (b != '\r'.code) sb.append(b.toChar())
            if (sb.length > 8192) throw IllegalStateException("ligne trop longue")
        }
        return sb.toString()
    }

    private fun readHeaders(input: InputStream): Map<String, String> {
        val h = mutableMapOf<String, String>()
        while (true) {
            if (h.size > 100) throw IllegalStateException("trop d'en-têtes")
            val line = readLine(input)
            if (line.isEmpty()) break
            val i = line.indexOf(':')
            if (i > 0) h[line.substring(0, i).trim().lowercase()] = line.substring(i + 1).trim()
        }
        return h
    }

    private fun respond(s: Socket, code: String, body: ByteArray, type: String = "text/plain; charset=utf-8") {
        s.getOutputStream().apply {
            write("HTTP/1.1 $code\r\nContent-Type: $type\r\nContent-Length: ${body.size}\r\nConnection: close\r\n\r\n".toByteArray())
            write(body); flush()
        }
    }

    private fun handle(sock: Socket) = sock.use { s ->
        s.soTimeout = 30_000
        val input = BufferedInputStream(s.getInputStream(), 256 * 1024)
        val line = readLine(input)
        val h = readHeaders(input)
        val parts = line.split(' ')
        val method = parts.getOrNull(0) ?: ""
        val path = (parts.getOrNull(1) ?: "").substringBefore('?')
        val len = h["content-length"]?.toLongOrNull() ?: 0L
        when {
            method == "GET" && path == "/ping" -> respond(s, "200 OK", "GlassDrop".toByteArray())
            method == "POST" && path == "/ask" -> {
                if (len > 65536) { respond(s, "413 Payload Too Large", "demande trop grande".toByteArray()); return@use }
                val buf = ByteArray(len.toInt())
                var off = 0
                while (off < buf.size) { val n = input.read(buf, off, buf.size - off); if (n < 0) break; off += n }
                val req = Request.parse(String(buf, 0, off))
                if (req == null) respond(s, "400 Bad Request", "demande illisible".toByteArray())
                else respond(s, "200 OK", handleRequest(req, viaLan = true).json().toByteArray(), "application/json")
            }
            method == "POST" && path == "/upload" -> {
                val token = h["x-token"] ?: ""
                val st = incoming[token]
                // Fichier suivant de la liste acceptée, taille exacte, un envoi à la fois.
                val expected = synchronized(incoming) {
                    if (st == null || st.busy || st.expires < System.currentTimeMillis()) null
                    else st.files.getOrNull(st.count)?.also { st.busy = true }
                }
                if (st == null || expected == null) {
                    respond(s, "403 Forbidden", "non autorisé".toByteArray()); return@use
                }
                if (h["content-length"] == null || len != expected.second) {
                    st.busy = false
                    respond(s, "400 Bad Request", "taille différente de l'annonce".toByteArray()); return@use
                }
                val name = safeFileName(expected.first)
                val from = st.from
                val index = st.count
                val total = st.files.size
                val saved = try {
                    save(name, len, input, from, index, total)
                } catch (e: Exception) {
                    val full507 = e.message == "Stockage plein"
                    runCatching { respond(s, if (full507) "507 Insufficient Storage" else "500 Internal Server Error", (e.message ?: "échec").toByteArray()) }
                    incoming.remove(token)
                    done(false, name, e.message ?: "échec", incoming = true)
                    return@use
                }
                respond(s, "200 OK", "OK".toByteArray())
                st.count += 1
                st.busy = false
                if (st.count >= total) {
                    incoming.remove(token)
                    val msg = if (total > 1) "$total fichiers reçus de $from" else "Reçu de $from"
                    done(true, name, msg, incoming = true, uri = saved.uri)
                    hotspot?.let { hs -> Thread { Thread.sleep(1500); hs.close(); if (hotspot === hs) hotspot = null }.start() }
                }
            }
            else -> respond(s, "404 Not Found", "inconnu".toByteArray())
        }
    }
}
