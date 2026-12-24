package com.benfach.ekdys.client

import android.content.ContentResolver
import android.net.Uri
import android.os.CancellationSignal
import android.provider.OpenableColumns
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.IOException
import java.io.InputStream
import java.util.concurrent.Executors
import java.util.concurrent.ForkJoinPool

internal val attachmentMimeTypes = setOf(
    "image/png", "image/jpeg", "text/plain", "text/csv", "application/json",
    "application/pdf", "audio/mp4", "video/mp4",
)

/** The activity keeps document grants. Only a selection token leaves this adapter. */
internal class AttachmentSources(private val resolver: ContentResolver) {
    private class Source(val uri: Uri) {
        private val opening = CancellationSignal()
        private var input: InputStream? = null
        @Volatile var released = false

        fun read(resolver: ContentResolver, buffer: ByteArray): Int {
            if (released) throw IOException()
            val stream = synchronized(this) { input } ?: open(resolver)
            return stream.read(buffer)
        }

        private fun open(resolver: ContentResolver): InputStream {
            val file = resolver.openAssetFileDescriptor(uri, "r", opening) ?: throw IOException()
            val stream = try {
                file.createInputStream()
            } catch (error: Exception) {
                file.close()
                throw error
            }
            synchronized(this) {
                if (!released) {
                    input = stream
                    return stream
                }
            }
            stream.close()
            throw IOException()
        }

        fun close() {
            val stream = synchronized(this) { input.also { input = null } }
            try {
                if (stream == null) opening.cancel() else stream.close()
            } catch (_: IOException) {
                // Read-only provider has already disconnected.
            }
        }
    }

    private val io = Executors.newSingleThreadExecutor()
    private val sources = mutableMapOf<Long, Source>()
    private var sequence = 0L

    fun describe(uri: Uri, signal: CancellationSignal? = null): Map<String, Any>? {
        val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        return try {
            resolver.query(uri, columns, null, null, null, signal)?.use {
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
                released.forEach { it.released = true }
                // Flutter releases after its last read. Acknowledge after wiping the read buffer.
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
        var bytes = buffer
        try {
            val read = try {
                source.read(resolver, buffer)
            } catch (_: Exception) {
                return result.error("attachment_read_failed", null, null)
            }
            when {
                source.released || read == 0 -> result.error("attachment_read_failed", null, null)
                read < 0 -> result.success(null)
                else -> {
                    if (read < count) bytes = buffer.copyOf(read)
                    result.success(bytes)
                }
            }
        } finally {
            if (bytes !== buffer) bytes.fill(0)
            buffer.fill(0)
        }
    }

    fun close() {
        val pending = sources.values.toList()
        pending.forEach { it.released = true }
        sources.clear()
        io.shutdown()
        // Activity destruction can interrupt a provider blocked on the I/O worker.
        if (pending.isNotEmpty()) {
            ForkJoinPool.commonPool().execute { pending.forEach { it.close() } }
        }
    }
}
