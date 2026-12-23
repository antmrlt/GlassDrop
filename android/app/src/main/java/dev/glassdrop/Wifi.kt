package dev.glassdrop

import android.annotation.SuppressLint
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.net.wifi.WifiNetworkSpecifier
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.net.Inet4Address
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.Socket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Réseau Wi-Fi temporaire rejoint pour un transfert. */
class Joined(private val cm: ConnectivityManager, private val cb: ConnectivityManager.NetworkCallback, val network: Network, val hostIp: String) {
    fun connect(port: Int, timeoutMs: Int = 4000): Socket =
        network.socketFactory.createSocket().apply { connect(InetSocketAddress(hostIp, port), timeoutMs) }

    fun close() = runCatching { cm.unregisterNetworkCallback(cb) }
}

/** Point d'accès local créé par ce téléphone. */
class Hotspot(private val res: WifiManager.LocalOnlyHotspotReservation, val info: HostInfo) {
    fun close() = runCatching { res.close() }
}

object Wifi {
    /**
     * Rejoint le réseau d'un autre appareil. Android affiche une fenêtre
     * "Se connecter à DIRECT-GD-…" la première fois : l'utilisateur confirme.
     */
    fun join(ctx: Context, h: HostInfo, timeoutSec: Long = 45): Joined {
        val cm = ctx.getSystemService(ConnectivityManager::class.java)
        val spec = WifiNetworkSpecifier.Builder().setSsid(h.ssid).setWpa2Passphrase(h.pass).build()
        val req = NetworkRequest.Builder()
            .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
            .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .setNetworkSpecifier(spec)
            .build()
        val latch = CountDownLatch(1)
        var net: Network? = null
        var failed = false
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) { net = network; latch.countDown() }
            override fun onUnavailable() { failed = true; latch.countDown() }
        }
        cm.requestNetwork(req, cb, Handler(Looper.getMainLooper()))
        if (!latch.await(timeoutSec, TimeUnit.SECONDS) || failed || net == null) {
            runCatching { cm.unregisterNetworkCallback(cb) }
            throw IllegalStateException("connexion au réseau de l'autre appareil refusée")
        }
        val n = net!!
        // L'hôte est le serveur DHCP du réseau temporaire.
        var ip = h.ip
        val lp = cm.getLinkProperties(n)
        val gw = (if (Build.VERSION.SDK_INT >= 30) lp?.dhcpServerAddress else null)
            ?: lp?.routes?.firstOrNull { it.gateway is Inet4Address && !it.gateway!!.isAnyLocalAddress }?.gateway
        if (gw is Inet4Address) ip = gw.hostAddress ?: ip
        return Joined(cm, cb, n, ip)
    }

    /** Crée un point d'accès local (cas téléphone → téléphone). */
    @SuppressLint("MissingPermission")
    fun host(ctx: Context, timeoutSec: Long = 15): Hotspot {
        val wm = ctx.applicationContext.getSystemService(WifiManager::class.java)
        val latch = CountDownLatch(1)
        var res: WifiManager.LocalOnlyHotspotReservation? = null
        var err: String? = null
        wm.startLocalOnlyHotspot(object : WifiManager.LocalOnlyHotspotCallback() {
            override fun onStarted(reservation: WifiManager.LocalOnlyHotspotReservation) { res = reservation; latch.countDown() }
            override fun onFailed(reason: Int) { err = "point d'accès impossible ($reason)"; latch.countDown() }
        }, Handler(Looper.getMainLooper()))
        if (!latch.await(timeoutSec, TimeUnit.SECONDS) || res == null) throw IllegalStateException(err ?: "point d'accès indisponible")
        val r = res!!
        val (ssid, pass) = if (Build.VERSION.SDK_INT >= 30) {
            val c = r.softApConfiguration
            @Suppress("DEPRECATION")
            ((if (Build.VERSION.SDK_INT >= 33) c.wifiSsid?.toString()?.trim('"') else c.ssid) ?: "") to (c.passphrase ?: "")
        } else {
            @Suppress("DEPRECATION")
            val c = r.wifiConfiguration
            @Suppress("DEPRECATION")
            (c?.SSID?.trim('"') ?: "") to (c?.preSharedKey?.trim('"') ?: "")
        }
        return Hotspot(r, HostInfo(ssid, pass, "", PORT))
    }

    /**
     * Adresse de ce téléphone sur son propre point d'accès (interface ap0,
     * swlan0, wlan1… selon les marques), attendue quelques secondes.
     */
    fun hotspotIp(waitMs: Long = 4000): String? {
        val end = System.currentTimeMillis() + waitMs
        while (System.currentTimeMillis() < end) {
            val ifs = runCatching { NetworkInterface.getNetworkInterfaces()?.toList() }.getOrNull().orEmpty()
                .filter { runCatching { it.isUp }.getOrDefault(false) }
            fun v4(i: NetworkInterface) = i.inetAddresses.toList().filterIsInstance<Inet4Address>().filter { it.isSiteLocalAddress }
            // Interface dédiée au point d'accès si elle existe ; sinon (Huawei…)
            // wlan0 bascule en point d'accès : son adresse finit alors par .1.
            val ip = ifs.filter { Regex("^(ap|swlan|softap|wlan[1-9])").containsMatchIn(it.name) }.flatMap { v4(it) }.firstOrNull()
                ?: ifs.filter { it.name.startsWith("wlan") }.flatMap { v4(it) }.firstOrNull { it.address[3] == 1.toByte() }
            if (ip != null) return ip.hostAddress
            Thread.sleep(250)
        }
        return null
    }
}
