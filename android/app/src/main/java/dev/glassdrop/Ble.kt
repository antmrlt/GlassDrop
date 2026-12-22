package dev.glassdrop

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattServer
import android.bluetooth.BluetoothGattServerCallback
import android.bluetooth.BluetoothGattService
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.bluetooth.le.AdvertiseCallback
import android.bluetooth.le.AdvertiseData
import android.bluetooth.le.AdvertiseSettings
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.os.Build
import android.os.ParcelUuid
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/**
 * Bluetooth LE : annonce "je suis là", détection des autres appareils,
 * serveur GATT (on reçoit des demandes) et client GATT (on en envoie).
 */
@SuppressLint("MissingPermission")
class Ble(private val ctx: Context, private val onRequest: (Request) -> Reply) {
    private val manager = ctx.getSystemService(BluetoothManager::class.java)
    private val adapter get() = manager.adapter
    private var server: BluetoothGattServer? = null
    /** Réponses par appareil : seul l'auteur de la demande peut lire la sienne. */
    private val replies = ConcurrentHashMap<String, Pair<ByteArray, Long>>()
    private val partial = ConcurrentHashMap<String, ByteArray>()

    /** Annonces connectables portant notre service (les PC) : adresse -> (rssi, vu à). */
    private val gattCandidates = ConcurrentHashMap<String, Pair<Int, Long>>()

    var error: String? = null
        private set

    val enabled get() = adapter?.isEnabled == true

    fun start(): Boolean {
        val a = adapter
        if (a == null || !a.isEnabled) {
            error = "Bluetooth désactivé"
            return false
        }
        return runCatching {
            startServer()
            advertise()
            scan()
            error = null
            true
        }.getOrElse {
            error = "Bluetooth : ${it.message}"
            false
        }
    }

    fun stop() {
        runCatching { adapter?.bluetoothLeAdvertiser?.stopAdvertising(advCallback) }
        runCatching { adapter?.bluetoothLeScanner?.stopScan(scanCallback) }
        runCatching { server?.close() }
        server = null
    }

    // ------------------------------------------------------------ annonce

    private val advCallback = object : AdvertiseCallback() {
        override fun onStartFailure(errorCode: Int) {
            error = "Annonce Bluetooth impossible ($errorCode)"
        }
    }

    private fun advertise() {
        val settings = AdvertiseSettings.Builder()
            .setAdvertiseMode(AdvertiseSettings.ADVERTISE_MODE_BALANCED)
            .setTxPowerLevel(AdvertiseSettings.ADVERTISE_TX_POWER_MEDIUM)
            .setConnectable(true)
            .build()
        val data = AdvertiseData.Builder()
            .setIncludeDeviceName(false)
            .addManufacturerData(COMPANY_ID, Identity.payload(ctx))
            .build()
        adapter.bluetoothLeAdvertiser?.startAdvertising(settings, data, advCallback)
    }

    // ------------------------------------------------------------ détection

    private val scanCallback = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, r: ScanResult) = handle(r)
        override fun onBatchScanResults(results: MutableList<ScanResult>) = results.forEach { handle(it) }
    }

    private fun handle(r: ScanResult) {
        val rec = r.scanRecord ?: return
        val addr = r.device.address
        if (rec.serviceUuids?.contains(ParcelUuid(SERVICE_UUID)) == true && r.isConnectable) {
            gattCandidates[addr] = r.rssi to System.currentTimeMillis()
        }
        val (kind, id, name) = Identity.parse(rec.getManufacturerSpecificData(COMPANY_ID)) ?: return
        if (id == Identity.id(ctx)) return
        Engine.seen(Device(id, name, kind, bleAddress = addr, rssi = r.rssi))
    }

    private fun scan() {
        val settings = ScanSettings.Builder().setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY).build()
        val filters = listOf(
            ScanFilter.Builder().setManufacturerData(COMPANY_ID, byteArrayOf(0x47, 0x44), byteArrayOf(-1, -1)).build(),
            ScanFilter.Builder().setServiceUuid(ParcelUuid(SERVICE_UUID)).build(),
        )
        adapter.bluetoothLeScanner?.startScan(filters, settings, scanCallback)
    }

    // ------------------------------------------------------------ serveur GATT

    private fun startServer() {
        val cb = object : BluetoothGattServerCallback() {
            override fun onCharacteristicWriteRequest(
                device: BluetoothDevice, requestId: Int, ch: BluetoothGattCharacteristic,
                preparedWrite: Boolean, responseNeeded: Boolean, offset: Int, value: ByteArray?,
            ) {
                if (responseNeeded) server?.sendResponse(device, requestId, BluetoothGatt.GATT_SUCCESS, 0, null)
                if (ch.uuid != CH_REQUEST || value == null || value.isEmpty()) return
                val flags = value[0].toInt()
                val key = device.address
                val prev = if (flags and 1 != 0) ByteArray(0) else (partial[key] ?: ByteArray(0))
                val all = prev + value.copyOfRange(1, value.size)
                if (all.size > 64 * 1024 || partial.size > 16) {
                    partial.remove(key) // demande trop grande ou trop d'appareils à la fois
                    return
                }
                if (flags and 2 != 0) {
                    partial.remove(key)
                    val req = Request.parse(String(all)) ?: return
                    Thread {
                        val r = onRequest(req).json().toByteArray()
                        val now = System.currentTimeMillis()
                        replies.entries.removeIf { now - it.value.second > 120_000 }
                        replies[key] = r to now
                    }.start()
                } else {
                    partial[key] = all
                }
            }

            override fun onCharacteristicReadRequest(device: BluetoothDevice, requestId: Int, offset: Int, ch: BluetoothGattCharacteristic) {
                val data = when (ch.uuid) {
                    CH_REPLY -> replies[device.address]?.first ?: ByteArray(0)
                    CH_INFO -> "${Identity.id(ctx)}|${KIND_PHONE}|${Hub.deviceName(ctx)}".toByteArray()
                    else -> ByteArray(0)
                }
                val slice = if (offset < data.size) data.copyOfRange(offset, data.size) else ByteArray(0)
                server?.sendResponse(device, requestId, BluetoothGatt.GATT_SUCCESS, offset, slice)
            }
        }
        val s = manager.openGattServer(ctx, cb) ?: error("serveur GATT indisponible")
        val svc = BluetoothGattService(SERVICE_UUID, BluetoothGattService.SERVICE_TYPE_PRIMARY)
        svc.addCharacteristic(
            BluetoothGattCharacteristic(
                CH_REQUEST,
                BluetoothGattCharacteristic.PROPERTY_WRITE or BluetoothGattCharacteristic.PROPERTY_WRITE_NO_RESPONSE,
                BluetoothGattCharacteristic.PERMISSION_WRITE,
            ),
        )
        svc.addCharacteristic(BluetoothGattCharacteristic(CH_REPLY, BluetoothGattCharacteristic.PROPERTY_READ, BluetoothGattCharacteristic.PERMISSION_READ))
        svc.addCharacteristic(BluetoothGattCharacteristic(CH_INFO, BluetoothGattCharacteristic.PROPERTY_READ, BluetoothGattCharacteristic.PERMISSION_READ))
        s.addService(svc)
        server = s
    }

    // ------------------------------------------------------------ client GATT

    /** Connexion GATT synchrone (à appeler hors du fil principal). */
    private inner class Link(address: String) : BluetoothGattCallback() {
        private val events = LinkedBlockingQueue<Pair<String, Any?>>()
        val gatt: BluetoothGatt = adapter.getRemoteDevice(address).connectGatt(ctx, false, this, BluetoothDevice.TRANSPORT_LE)
        var mtu = 23

        override fun onConnectionStateChange(g: BluetoothGatt, status: Int, newState: Int) {
            events.put((if (newState == BluetoothProfile.STATE_CONNECTED && status == BluetoothGatt.GATT_SUCCESS) "connected" else "disconnected") to null)
        }
        override fun onMtuChanged(g: BluetoothGatt, m: Int, status: Int) {
            if (status == BluetoothGatt.GATT_SUCCESS) mtu = m
            events.put("mtu" to null)
        }
        override fun onServicesDiscovered(g: BluetoothGatt, status: Int) { events.put("services" to status) }
        override fun onCharacteristicWrite(g: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) { events.put("write" to status) }
        override fun onCharacteristicRead(g: BluetoothGatt, c: BluetoothGattCharacteristic, value: ByteArray, status: Int) {
            events.put("read" to (if (status == BluetoothGatt.GATT_SUCCESS) value else null))
        }
        @Deprecated("API < 33")
        override fun onCharacteristicRead(g: BluetoothGatt, c: BluetoothGattCharacteristic, status: Int) {
            @Suppress("DEPRECATION")
            events.put("read" to (if (status == BluetoothGatt.GATT_SUCCESS) c.value else null))
        }

        fun await(kind: String, sec: Long = 10): Pair<String, Any?>? {
            val end = System.currentTimeMillis() + sec * 1000
            while (true) {
                val left = end - System.currentTimeMillis()
                if (left <= 0) return null
                val e = events.poll(left, TimeUnit.MILLISECONDS) ?: return null
                if (e.first == "disconnected") return null
                if (e.first == kind) return e
            }
        }

        fun ch(uuid: java.util.UUID) = gatt.getService(SERVICE_UUID)?.getCharacteristic(uuid)

        fun open(): Boolean {
            if (await("connected", 12) == null) return false
            gatt.requestMtu(247)
            await("mtu", 4)
            gatt.discoverServices()
            return await("services", 10)?.second == BluetoothGatt.GATT_SUCCESS && ch(CH_REQUEST) != null
        }

        fun write(c: BluetoothGattCharacteristic, v: ByteArray): Boolean {
            val ok = if (Build.VERSION.SDK_INT >= 33) {
                gatt.writeCharacteristic(c, v, BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT) == BluetoothStatusCodes.SUCCESS
            } else {
                @Suppress("DEPRECATION")
                run { c.value = v; c.writeType = BluetoothGattCharacteristic.WRITE_TYPE_DEFAULT; gatt.writeCharacteristic(c) }
            }
            return ok && await("write")?.second == BluetoothGatt.GATT_SUCCESS
        }

        fun read(c: BluetoothGattCharacteristic): ByteArray? {
            if (!gatt.readCharacteristic(c)) return null
            return await("read")?.second as? ByteArray
        }

        fun close() = runCatching { gatt.disconnect(); gatt.close() }
    }

    /** Trouve une adresse GATT joignable pour l'appareil `target` (cas des PC). */
    private fun openFor(target: Device): Link? {
        target.bleAddress?.let { a ->
            val l = Link(a)
            if (l.open()) return l
            l.close()
        }
        // Les PC annoncent leur identité sur une adresse non connectable : on
        // essaie les serveurs GlassDrop proches et on vérifie leur INFO.
        val now = System.currentTimeMillis()
        val cands = gattCandidates.filter { now - it.value.second < 30_000 && it.key != target.bleAddress }
            .entries.sortedByDescending { it.value.first }.map { it.key }
        for (a in cands.take(4)) {
            val l = Link(a)
            if (l.open()) {
                val info = l.ch(CH_INFO)?.let { l.read(it) }?.let { String(it) }
                if (info?.substringBefore('|') == target.id) return l
            }
            l.close()
        }
        return null
    }

    /** Envoie une demande et attend la décision de l'autre appareil. */
    fun sendRequest(target: Device, req: Request, timeoutMs: Long = 70_000): Reply {
        val link = openFor(target) ?: throw IllegalStateException("${target.name} injoignable en Bluetooth")
        try {
            val reqCh = link.ch(CH_REQUEST)!!
            val replyCh = link.ch(CH_REPLY) ?: throw IllegalStateException("service GlassDrop incomplet")
            val body = req.json().toByteArray()
            val chunk = (link.mtu - 4).coerceIn(16, 500)
            val parts = body.toList().chunked(chunk).map { it.toByteArray() }
            parts.forEachIndexed { i, p ->
                val flags = (if (i == 0) 1 else 0) or (if (i == parts.lastIndex) 2 else 0)
                if (!link.write(reqCh, byteArrayOf(flags.toByte()) + p)) throw IllegalStateException("envoi de la demande impossible")
            }
            val end = System.currentTimeMillis() + timeoutMs
            while (System.currentTimeMillis() < end) {
                Thread.sleep(500)
                val bytes = link.read(replyCh) ?: continue
                val rep = Reply.parse(String(bytes)) ?: continue
                if (rep.token == req.token) return rep
            }
            throw IllegalStateException("pas de réponse")
        } finally {
            link.close()
        }
    }
}
