package com.benfach.ekdys.client

import android.app.Activity
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.os.CancellationSignal
import android.os.PersistableBundle
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel.Result
import java.util.concurrent.Executors
import java.util.concurrent.ForkJoinPool

/** Only the focused activity can submit a copy or receive a new source grant. */
internal class AttachmentClipboard(private val activity: Activity, private val sources: AttachmentSources) {
    private class Paste(val result: Result) {
        val signal = CancellationSignal()
    }

    private val type = "application/vnd.ekdys.attachment"
    private val clipboard get() = activity.getSystemService(ClipboardManager::class.java)
    private val io = Executors.newSingleThreadExecutor()
    private var pending: Paste? = null

    fun handle(call: MethodCall, result: Result): Boolean {
        when (call.method) {
            "attachmentClipboardLimit" -> result.success(clipboardAttachmentLimit)
            "copyLocalAttachment" -> result.success(copy(call.arguments))
            "pasteLocalAttachment" -> {
                if (call.arguments == null) paste(result)
                else result.error("local_attachment_invalid", null, null)
            }
            else -> return false
        }
        return true
    }

    private fun copy(arguments: Any?): Boolean {
        val data = arguments as? Map<*, *> ?: return false
        return useClipboardPayload(data["bytes"] as? ByteArray, data["name"]) { bytes, name ->
            if (data.keys != setOf("bytes", "name") || !activity.hasWindowFocus()) return false
            try {
                val manager = clipboard ?: return false
                val description = ClipDescription("Ekdys", arrayOf(type)).apply {
                    extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
                }
                val item = Intent(type).putExtra("bytes", bytes).putExtra("name", name)
                manager.setPrimaryClip(ClipData(description, ClipData.Item(item)))
                true
            } catch (_: RuntimeException) {
                false
            }
        }
    }

    private fun paste(result: Result) {
        if (!activity.hasWindowFocus() || pending != null) {
            return result.error("local_attachment_cancelled", null, null)
        }
        val clip = try {
            clipboard?.primaryClip
        } catch (_: RuntimeException) {
            return result.error("local_attachment_invalid", null, null)
        }
        if (clip?.itemCount != 1) return result.success(null)
        val item = clip.getItemAt(0)
        if (clip.description.hasMimeType(type)) {
            val payload = try {
                item.intent?.takeIf { it.action == type }?.let {
                    it.getStringExtra("name") to it.getByteArrayExtra("bytes")
                }
            } catch (_: RuntimeException) {
                null
            }
            val delivered = useClipboardPayload(payload?.second, payload?.first) { bytes, name ->
                result.success(if (name == null) mapOf("bytes" to bytes) else mapOf("bytes" to bytes, "name" to name))
                true
            }
            if (!delivered) result.error("local_attachment_invalid", null, null)
            return
        }
        val uri = item.uri
        if (uri?.scheme != "content") return result.success(null)
        val request = Paste(result)
        pending = request
        io.execute {
            if (request.signal.isCanceled) return@execute
            val mime = try { activity.contentResolver.getType(uri) } catch (_: Exception) { null }
            val supported = mime in attachmentMimeTypes
            val metadata = if (supported && !request.signal.isCanceled) sources.describe(uri, request.signal) else null
            activity.runOnUiThread {
                if (pending !== request) return@runOnUiThread
                pending = null
                when {
                    !activity.hasWindowFocus() -> result.error("local_attachment_cancelled", null, null)
                    !supported -> result.success(null)
                    metadata == null -> result.error("local_attachment_invalid", null, null)
                    else -> result.success(sources.register(uri, metadata))
                }
            }
        }
    }

    fun cancel() {
        val request = pending ?: return
        pending = null
        // Revocation is immediate. Provider cancellation can block on Binder.
        ForkJoinPool.commonPool().execute { request.signal.cancel() }
        request.result.error("local_attachment_cancelled", null, null)
    }

    fun close() {
        cancel()
        io.shutdown()
    }
}
