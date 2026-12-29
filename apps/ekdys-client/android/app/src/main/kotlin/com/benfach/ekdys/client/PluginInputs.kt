package com.benfach.ekdys.client

import android.content.ContentResolver
import android.net.Uri
import android.os.CancellationSignal
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel.Result
import java.io.IOException
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/** The picker transfers only the system grant, never a path or the manifest buffers. */
internal fun ContentResolver.pluginCursor(parts: Map<Long, Uri>): PluginCursor {
    val opening = CancellationSignal()
    val last = if (-1L in parts) -1L else parts.size.toLong() - 1
    return PluginCursor(last, opening::cancel) { number ->
        val uri = parts[number] ?: throw IOException()
        val descriptor = openAssetFileDescriptor(uri, "r", opening) ?: throw IOException()
        try {
            descriptor.createInputStream()
        } catch (failure: Exception) {
            descriptor.close()
            throw failure
        }
    }
}

/** The UI thread publishes and revokes grants. Workers remove them only after retirement. */
internal class PluginInputs(private val createWorkers: () -> ExecutorService = Executors::newCachedThreadPool) {
    class Selection(val fields: Map<String, Any>, val cursor: PluginCursor? = null)

    private val inputs = mutableMapOf<Long, PluginTransfer>()
    private var workers: ExecutorService? = null
    private var sequence = 0L
    private var closed = false

    fun deliver(selection: Selection, reply: (Map<String, Any>) -> Unit) {
        check(!closed)
        val cursor = selection.cursor ?: return reply(selection.fields)
        val token = ++sequence
        val input = synchronized(this) {
            // Cancellation runs independently, even when all current providers block.
            val io = workers ?: createWorkers().also { workers = it }
            PluginTransfer(cursor, io) { retire(token) }.also { inputs[token] = it }
        }
        try {
            reply(selection.fields + ("pluginInput" to token))
        } catch (_: RuntimeException) {
            input.release()
        }
    }

    private fun retire(token: Long) {
        val idle = synchronized(this) {
            inputs.remove(token)
            if (inputs.isEmpty()) workers.also { workers = null } else null
        }
        idle?.shutdown()
    }

    @Synchronized
    private fun lookup(token: Long) = inputs[token]

    fun handle(call: MethodCall, result: Result): Boolean {
        when (call.method) {
            "releasePluginInput" -> {
                val input = integer(call.arguments)?.let(::lookup)
                if (input == null) result.success(null)
                else input.release().whenComplete { _, failure ->
                    if (failure == null) result.success(null) else result.error("package_unreadable", null, null)
                }
            }
            "readPluginInput" -> {
                val fields = (call.arguments as? List<*>)?.takeIf { it.size == 5 }?.mapNotNull(::integer)
                val input = fields?.firstOrNull()?.let(::lookup)
                if (input == null || fields.size != 5 || fields[4] !in 1..256L * 1024) {
                    result.error("package_unreadable", null, null)
                } else {
                    input.pull(fields[1], fields[2], fields[3], fields[4].toInt()) { bytes ->
                        if (bytes == null) result.error("package_unreadable", null, null) else result.success(bytes)
                    }
                }
            }
            else -> return false
        }
        return true
    }

    private fun integer(value: Any?): Long? = when (value) {
        is Int -> value.toLong()
        is Long -> value
        else -> null
    }

    fun close() {
        closed = true
        val active = synchronized(this) { inputs.values.toList() }
        active.forEach { it.release() }
    }
}
