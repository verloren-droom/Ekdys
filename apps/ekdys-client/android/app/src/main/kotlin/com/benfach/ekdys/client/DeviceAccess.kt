package com.benfach.ekdys.client

import dev.ekdys.cli.ClipboardAdapter
import org.json.JSONObject
import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothManager
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanResult
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.nfc.NdefRecord
import android.nfc.NfcAdapter
import android.nfc.tech.Ndef
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.os.VibrationEffect
import android.os.Vibrator
import android.provider.Settings
import io.flutter.plugin.common.MethodChannel
import java.nio.ByteBuffer
import kotlin.math.roundToInt

/** Only the foreground Activity owns hardware. Each request has its own cleanup and deadline. */
internal class DeviceAccess(private val activity: MainActivity, channel: MethodChannel) {
    private class Request(val id: String, val capability: String, val reply: MethodChannel.Result,
                          val deadline: Long, val text: String?, val notification: List<*>?) {
        var waitingForFocus = false
        var stop: () -> Unit = {}
        val timers = Handler(Looper.getMainLooper())
    }

    private var current: Request? = null
    private var prompting: Request? = null
    val requestingPermission: Boolean get() = prompting != null
    private val permissionCode = 5180
    private val notificationOperation = "client.notification.show"

    init {
        channel.setMethodCallHandler { call, reply ->
            when (call.method) {
                "available" -> {
                    val feature = when (call.arguments) {
                        "client.bluetooth.scan" -> PackageManager.FEATURE_BLUETOOTH_LE
                        "client.nfc.read" -> PackageManager.FEATURE_NFC
                        "client.camera.capture" -> PackageManager.FEATURE_CAMERA_ANY
                        "client.microphone.record" -> PackageManager.FEATURE_MICROPHONE
                        "client.location.approximate" -> PackageManager.FEATURE_LOCATION_NETWORK
                        else -> null
                    }
                    reply.success(when (call.arguments) {
                        "client.haptics.pulse" -> (activity.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator)?.hasVibrator() == true
                        "client.clipboard.read", "client.clipboard.write", notificationOperation -> true
                        else -> feature != null && (call.arguments != "client.bluetooth.scan" || Build.VERSION.SDK_INT >= 31) &&
                            activity.packageManager.hasSystemFeature(feature)
                    })
                }
                "cancel" -> {
                    current?.takeIf { it.id == call.arguments }?.let { finish(it, "cancelled") }
                    reply.success(null)
                }
                "authorize", "perform" -> {
                    val id = call.argument<String>("request")
                    val capability = call.argument<String>("capability")
                    val passive = call.argument<Boolean>("passive") == true
                    val limit = call.argument<Number>("timeoutMs")?.toLong()
                    if (id == null || capability == null || limit == null || limit !in 1..45_000 ||
                        current != null || !activity.hasWindowFocus() ||
                        (passive && capability != notificationOperation)) {
                        reply.success(mapOf("status" to "unavailable"))
                    } else {
                        val request = Request(id, capability, reply, SystemClock.elapsedRealtime() + limit, call.argument<String>("text"),
                            call.argument<List<*>>("notification"))
                        current = request
                        request.timers.postDelayed({ finish(request, "timeout") }, limit)
                        run(request) {
                            if (call.method == "authorize" && passive) {
                                finish(request, if (authorized(request)) "authorized" else "denied")
                            }
                            else if (call.method == "authorize") authorize(request)
                            else if (authorized(request)) execute(request)
                            else finish(request, "denied")
                        }
                    }
                }
                else -> reply.notImplemented()
            }
        }
    }

    private fun permission(request: Request): String? = when (request.capability) {
        "client.camera.capture" -> Manifest.permission.CAMERA
        "client.microphone.record" -> Manifest.permission.RECORD_AUDIO
        "client.bluetooth.scan" -> if (Build.VERSION.SDK_INT >= 31) Manifest.permission.BLUETOOTH_SCAN else null
        "client.location.approximate" -> Manifest.permission.ACCESS_COARSE_LOCATION
        notificationOperation -> if (Build.VERSION.SDK_INT >= 33) Manifest.permission.POST_NOTIFICATIONS else null
        else -> null
    }

    private fun authorized(request: Request): Boolean = if (request.capability == notificationOperation) {
        activity.canPostPluginNotification()
    } else permission(request)?.let { activity.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED } ?: true

    private fun authorize(request: Request) {
        val permission = permission(request)
        if (permission != null && activity.checkSelfPermission(permission) != PackageManager.PERMISSION_GRANTED) {
            if (requestingPermission || activity.requestingNotificationPermission) { finish(request, "unavailable"); return }
            prompting = request
            activity.requestPermissions(arrayOf(permission), permissionCode)
        } else finish(request, if (authorized(request)) "authorized" else "denied")
    }

    fun permissionResult(code: Int): Boolean {
        if (code != permissionCode) return false
        val request = prompting
        prompting = null
        if (request != null && current === request) run(request) {
            if (!authorized(request)) finish(request, "denied")
            else if (activity.hasWindowFocus()) finish(request, "authorized")
            else request.waitingForFocus = true
        }
        return true
    }

    private fun run(request: Request, action: () -> Unit) {
        try {
            action()
        } catch (_: SecurityException) {
            finish(request, "denied")
        } catch (_: RuntimeException) {
            finish(request, "failed")
        }
    }

    @SuppressLint("MissingPermission")
    private fun execute(request: Request) {
        if (SystemClock.elapsedRealtime() >= request.deadline) { finish(request, "timeout"); return }
        when (request.capability) {
            "client.bluetooth.scan" -> scan(request)
            "client.clipboard.read", "client.clipboard.write" -> {
                val write = request.capability == "client.clipboard.write"
                val args = JSONObject().put("clipboardVersion", 1).put("operation", if (write) "write" else "read")
                if (write) args.put("text", request.text) else args.put("maxBytes", 512)
                val bytes = ClipboardAdapter.exchange(activity, activity.hasWindowFocus(), args.toString().toByteArray())
                val response = JSONObject(String(bytes, Charsets.UTF_8))
                bytes.fill(0)
                when (response.optString("operation")) {
                    "write" -> finish(request, "ok")
                    "read" -> finish(request, "ok", mapOf("text" to response.getString("text")))
                    else -> finish(request, when {
                        response.optString("code") == "clipboard_denied" -> "denied"
                        write -> "unknown"
                        else -> "unavailable"
                    })
                }
            }
            notificationOperation -> {
                val labels = request.notification?.filterIsInstance<String>()
                if (labels?.size != 2 || labels.any { it.isEmpty() || it.toByteArray().size > 512 }) {
                    finish(request, "failed")
                } else {
                    finish(request, if (activity.showPluginNotification(labels[0], labels[1])) "ok" else "failed")
                }
            }
            "client.nfc.read" -> readTag(request)
            "client.camera.capture", "client.microphone.record" -> {
                val capture = DeviceCapture(activity) { status, data -> finish(request, status, data) }
                request.stop = capture::stop
                if (request.capability == "client.camera.capture") capture.photograph() else capture.microphone()
            }
            "client.location.approximate" -> locate(request)
            "client.haptics.pulse" -> {
                val vibrator = activity.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
                if (vibrator == null || !vibrator.hasVibrator()) { finish(request, "unavailable"); return }
                if (Settings.System.getInt(activity.contentResolver, Settings.System.HAPTIC_FEEDBACK_ENABLED, 1) == 0) {
                    finish(request, "denied"); return
                }
                if (Build.VERSION.SDK_INT >= 26) vibrator.vibrate(VibrationEffect.createOneShot(25, VibrationEffect.DEFAULT_AMPLITUDE))
                else @Suppress("DEPRECATION") vibrator.vibrate(25)
                finish(request, "ok")
            }
            else -> finish(request, "unavailable")
        }
    }

    @SuppressLint("MissingPermission")
    private fun scan(request: Request) {
        // Earlier Android versions require location permission to discover BLE devices.
        if (Build.VERSION.SDK_INT < 31) { finish(request, "unavailable"); return }
        val scanner = activity.getSystemService(BluetoothManager::class.java)?.adapter?.bluetoothLeScanner
        if (scanner == null) { finish(request, "unavailable"); return }
        val callback = object : ScanCallback() {
            override fun onScanResult(type: Int, result: ScanResult) {
                finish(request, "ok", mapOf("nearby" to true))
            }
            override fun onScanFailed(code: Int) { finish(request, "failed") }
        }
        request.stop = { scanner.stopScan(callback) }
        scanner.startScan(callback)
        request.timers.postDelayed({ finish(request, "ok", mapOf("nearby" to false)) }, 4_000)
    }

    private fun readTag(request: Request) {
        val adapter = NfcAdapter.getDefaultAdapter(activity)
        if (adapter == null || !adapter.isEnabled) { finish(request, "unavailable"); return }
        request.stop = { adapter.disableReaderMode(activity) }
        val modes = NfcAdapter.FLAG_READER_NFC_A or NfcAdapter.FLAG_READER_NFC_B or
            NfcAdapter.FLAG_READER_NFC_F or NfcAdapter.FLAG_READER_NFC_V
        adapter.enableReaderMode(activity, { tag ->
            activity.runOnUiThread {
                if (current !== request) return@runOnUiThread
                run(request) {
                    val record = Ndef.get(tag)?.cachedNdefMessage?.records?.firstOrNull {
                        it.tnf == NdefRecord.TNF_WELL_KNOWN && it.type.contentEquals(NdefRecord.RTD_TEXT)
                    }
                    val text = record?.payload?.let(::tagText)
                    if (text == null) finish(request, "unavailable")
                    else finish(request, "ok", mapOf("text" to text))
                }
            }
        }, modes, null)
    }

    private fun tagText(payload: ByteArray): String? {
        if (payload.isEmpty()) return null
        val flags = payload[0].toInt() and 255
        val start = 1 + (flags and 63)
        if (flags >= 64 || payload.size - start !in 1..256) return null
        return try {
            Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(payload, start, payload.size - start))
                .toString().takeUnless { it.any(Char::isISOControl) }
        } catch (_: java.nio.charset.CharacterCodingException) { null }
    }

    @SuppressLint("MissingPermission")
    private fun locate(request: Request) {
        val manager = activity.getSystemService(LocationManager::class.java)
        val provider = LocationManager.NETWORK_PROVIDER
        if (!manager.isProviderEnabled(provider)) { finish(request, "unavailable"); return }
        val listener = object : LocationListener {
            override fun onLocationChanged(location: Location) {
                if (SystemClock.elapsedRealtimeNanos() - location.elapsedRealtimeNanos !in 0L..60_000_000_000L) return
                finish(request, "ok", mapOf("latitudeTenths" to (location.latitude * 10).roundToInt(),
                    "longitudeTenths" to (location.longitude * 10).roundToInt()))
            }
            override fun onProviderDisabled(provider: String) { finish(request, "unavailable") }
            override fun onProviderEnabled(provider: String) = Unit
            @Deprecated("Legacy provider callback")
            override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) = Unit
        }
        request.stop = { manager.removeUpdates(listener) }
        manager.requestLocationUpdates(provider, 0, 0f, listener, Looper.getMainLooper())
    }

    private fun finish(request: Request, status: String, data: Map<String, Any> = emptyMap()) {
        if (current !== request) return
        current = null
        request.timers.removeCallbacksAndMessages(null)
        var outcome = when {
            status != "ok" -> status
            SystemClock.elapsedRealtime() >= request.deadline -> "timeout"
            !authorized(request) -> "denied"
            else -> "ok"
        }
        try { request.stop() } catch (_: RuntimeException) { outcome = "failed" }
        request.reply.success(if (outcome == "ok") data + ("status" to outcome) else mapOf("status" to outcome))
    }

    fun focusRestored() {
        current?.takeIf { it.waitingForFocus }?.let {
            finish(it, if (authorized(it)) "authorized" else "denied")
        }
    }

    fun cancel() { current?.let { finish(it, "cancelled") } }
}
