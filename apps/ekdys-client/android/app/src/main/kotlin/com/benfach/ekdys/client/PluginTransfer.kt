package com.benfach.ekdys.client

import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/** One reader per grant. No provider or channel callback holds the state lock. */
internal class PluginTransfer(
    private val cursor: PluginCursor,
    private val io: Executor,
    private val onReleased: () -> Unit = {},
) {
    private var reading = false
    private var pending = 0
    private val drained = CompletableFuture<Void>()
    private var retirement: CompletableFuture<Void>? = null

    fun pull(part: Long, length: Long, offset: Long, count: Int, reply: (ByteArray?) -> Unit) {
        val accepted = synchronized(this) {
            if (retirement != null || reading || cursor.closed) false else {
                reading = true
                pending++
                true
            }
        }
        if (!accepted) return reply(null)
        try {
            io.execute {
                if (cursor.closed) return@execute deliver(null, reply)
                val buffer = ByteArray(count)
                try {
                    cursor.read(part, length, offset, buffer)
                } catch (_: Exception) {
                    // The cursor has already wiped the failed read and closed its stream.
                    return@execute deliver(null, reply)
                }
                deliver(buffer, reply)
            }
        } catch (_: RejectedExecutionException) {
            deliver(null, reply)
        }
    }

    private fun deliver(buffer: ByteArray?, reply: (ByteArray?) -> Unit) {
        // Flutter can request the next block as soon as the channel copies this one.
        // Allow the next read while still accounting for the previous buffer until wiped.
        val last = cursor.closed
        val bytes = synchronized(this) {
            if (buffer != null) reading = false
            if (retirement == null) buffer else null
        }
        var delivered = false
        try {
            reply(bytes)
            delivered = true
        } catch (_: RuntimeException) {
            // The engine may have detached. Never attempt a second reply.
        } finally {
            buffer?.fill(0)
            if (!delivered || bytes == null || last) release()
            val retired = synchronized(this) {
                pending--
                pending == 0 && retirement != null
            }
            if (retired) drained.complete(null)
        }
    }

    /** Acknowledge once both the provider and the borrowed reply buffer are gone. */
    fun release(): CompletableFuture<Void> {
        val done = synchronized(this) {
            retirement?.let { return it }
            val close = cursor.cancel()
            val result = if (pending > 0) CompletableFuture.allOf(close, drained) else close
            retirement = result
            result
        }
        done.whenComplete { _, _ -> onReleased() }
        return done
    }
}
