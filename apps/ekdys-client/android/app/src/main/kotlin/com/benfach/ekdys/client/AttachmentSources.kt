package com.benfach.ekdys.client

import android.app.Activity
import android.net.Uri
import android.provider.OpenableColumns
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.InputStream
import java.util.concurrent.Executors

/** The activity keeps document grants. Only a selection token leaves this adapter. */
internal class AttachmentSources(private val activity: Activity) {
    private class Source(val uri: Uri) {
        var input: InputStream? = null

        fun close() {
            val stream = input
            input = null
            try {
                stream?.close()
            } catch (_: java.io.IOException) {
                // Read-only provider has already disconnected.
            }
        }
    }

    private val io = Executors.newSingleThreadExecutor()
    private val sources = mutableMapOf<Long, Source>()
    private var sequence = 0L
    @Volatile private var closed = false

    fun describe(uri: Uri): Map<String, Any>? {
        val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        return try {
            activity.contentResolver.query(uri, columns, null, null, null)?.use {
                if (!it.moveToFirst()) return null
                val name = it.getString(it.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME)) ?: return null
                val size = it.getColumnIndex(OpenableColumns.SIZE)
                buildMap {
                    put("name", name)
                    if (size >= 0 && !it.isNull(size)) {
                        val bytes = it.getLong(size)
                        if (bytes >= 0) put("size", bytes)
                    }
                }
            }
        } catch (_: Exception) {
            null
        }
    }

    fun register(uri: Uri, metadata: Map<String, Any>): Map<String, Any> {
        val token = ++sequence
        sources[token] = Source(uri)
        return metadata + ("source" to token)
    }

    fun handle(call: MethodCall, result: MethodChannel.Result): Boolean {
        when (call.method) {
            "readAttachmentSource" -> {
                val args = call.arguments as List<*>
                val source = sources[(args[0] as Number).toLong()]
                val count = args[1] as Int
                if (source == null || count <= 0) {
                    result.error("attachment_read_failed", null, null)
                } else io.execute { read(source, count, result) }
            }
            "releaseAttachmentSources" -> {
                val released = (call.arguments as List<*>).mapNotNull { sources.remove((it as Number).toLong()) }
                io.execute {
                    released.forEach { it.close() }
                    result.success(null)
                }
            }
            else -> return false
        }
        return true
    }

    private fun read(source: Source, count: Int, result: MethodChannel.Result) {
        val buffer = ByteArray(count)
        try {
            val input = source.input ?: activity.contentResolver.openInputStream(source.uri)
                ?.also { source.input = it } ?: throw java.io.IOException()
            val read = input.read(buffer)
            if (closed || read == 0) throw java.io.IOException()
            if (read < 0) {
                result.success(null)
            } else {
                val bytes = if (read == count) buffer else buffer.copyOf(read)
                result.success(bytes)
                if (bytes !== buffer) bytes.fill(0)
            }
        } catch (_: Exception) {
            result.error("attachment_read_failed", null, null)
        } finally {
            buffer.fill(0)
        }
    }

    fun close() {
        closed = true
        val pending = sources.values.toList()
        sources.clear()
        io.execute { pending.forEach { it.close() } }
        io.shutdown()
    }
}
