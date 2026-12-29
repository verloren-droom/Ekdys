package com.benfach.ekdys.client

import java.io.Closeable
import java.io.InputStream
import java.util.concurrent.CancellationException
import java.util.concurrent.CompletableFuture

/** A single reader advances through one archive (-1) or contiguous packs (0..lastPart). */
internal class PluginCursor(
    private val lastPart: Long,
    private val cancelOpen: () -> Unit = {},
    private val open: (Long) -> InputStream,
) : Closeable {
    private var part = if (lastPart == -1L) -1L else 0L
    private var position = 0L
    private var size = 0L
    private var opening = false
    private var active: InputStream? = null
    @Volatile var closed = false
        private set

    fun read(number: Long, length: Long, offset: Long, bytes: ByteArray) {
        try {
            if (closed) throw CancellationException()
            require(number == part && offset == position)
            require(bytes.isNotEmpty() && length > 0 && offset <= length - bytes.size)
            val input = stream(number, length)
            require(length == size)
            var filled = 0
            while (filled < bytes.size) {
                if (closed) throw CancellationException()
                val count = input.read(bytes, filled, bytes.size - filled)
                check(count > 0)
                filled += count
            }
            if (closed) throw CancellationException()
            position += bytes.size
            if (position == size) {
                check(input.read() == -1)
                synchronized(this) {
                    if (closed) throw CancellationException()
                    active = null
                }
                input.close()
                if (part == lastPart) closed = true else part++
                position = 0
            }
        } catch (failure: Exception) {
            bytes.fill(0)
            close()
            throw failure
        }
    }

    private fun stream(number: Long, length: Long): InputStream {
        synchronized(this) {
            if (closed) throw CancellationException()
            active?.let { return it }
            opening = true
        }
        val opened = try {
            open(number)
        } finally {
            synchronized(this) { opening = false }
        }
        synchronized(this) {
            if (!closed) {
                active = opened
                size = length
                return opened
            }
        }
        opened.close()
        throw CancellationException()
    }

    // Claim the sole outstanding provider operation before scheduling any work.
    @Synchronized
    private fun detach(): (() -> Unit)? {
        if (closed) return null
        closed = true
        val stream = active
        active = null
        return when {
            stream != null -> stream::close
            opening -> cancelOpen
            else -> null
        }
    }

    fun cancel(): CompletableFuture<Void> {
        val stop = detach() ?: return CompletableFuture.completedFuture(null)
        return CompletableFuture.runAsync { stop() }
    }

    override fun close() {
        detach()?.invoke()
    }
}
