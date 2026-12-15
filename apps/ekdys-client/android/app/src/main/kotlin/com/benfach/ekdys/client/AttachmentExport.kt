package com.benfach.ekdys.client

import android.app.Activity
import android.content.Intent
import android.net.Uri
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

internal const val reviewedDocumentLimit = 1024 * 1024

internal class AttachmentExport(private val activity: Activity) {
    private var picker: MethodChannel.Result? = null
    private var destination: Pair<Long, Uri>? = null
    private var sequence = 0L

    fun handle(call: MethodCall, result: MethodChannel.Result): Boolean {
        when (call.method) {
            "chooseAttachmentDestination" -> choose(call.arguments as? String, result)
            "writeAttachment" -> write(
                call.argument<Number>("token")?.toLong(),
                call.argument<ByteArray>("bytes"),
                result,
            )
            "releaseAttachmentDestination" -> {
                if (destination?.first == (call.arguments as? Number)?.toLong()) destination = null
                result.success(null)
            }
            else -> return false
        }
        return true
    }

    private fun choose(name: String?, result: MethodChannel.Result) {
        if (picker != null || destination != null || sequence == Long.MAX_VALUE ||
            name.isNullOrEmpty() || name.toByteArray().size > 64 ||
            name.any { it.isISOControl() || it in "\\/:" }) {
            result.error("attachment_save_unavailable", null, null)
            return
        }
        picker = result
        try {
            activity.startActivityForResult(
                Intent(Intent.ACTION_CREATE_DOCUMENT)
                    .addCategory(Intent.CATEGORY_OPENABLE)
                    .setType("application/octet-stream")
                    .putExtra(Intent.EXTRA_TITLE, name),
                ActivityRequest.EXPORT_ATTACHMENT.code,
            )
        } catch (_: Exception) {
            picker = null
            result.error("attachment_save_unavailable", null, null)
        }
    }

    fun selected(request: Int, code: Int, data: Intent?): Boolean {
        if (request != ActivityRequest.EXPORT_ATTACHMENT.code) return false
        val result = picker ?: return true
        picker = null
        val uri = data?.data
        if (code != Activity.RESULT_OK || uri?.scheme != "content") {
            result.success(null)
        } else {
            val token = ++sequence
            destination = Pair(token, uri)
            result.success(token)
        }
        return true
    }

    private fun write(token: Long?, bytes: ByteArray?, result: MethodChannel.Result) {
        val target = destination
        if (target == null || token != target.first ||
            bytes == null || bytes.size !in 1..reviewedDocumentLimit) {
            bytes?.fill(0)
            result.error("attachment_save_unavailable", null, null)
            return
        }
        destination = null
        Thread {
            val saved = try {
                activity.contentResolver.openOutputStream(target.second, "wt")?.use {
                    it.write(bytes)
                    it.flush()
                } ?: error("output unavailable")
                true
            } catch (_: Exception) {
                false
            } finally {
                bytes.fill(0)
            }
            activity.runOnUiThread {
                if (saved) result.success(null)
                else result.error("attachment_save_failed", null, null)
            }
        }.start()
    }

    fun close() {
        picker?.success(null)
        picker = null
        destination = null
    }
}
