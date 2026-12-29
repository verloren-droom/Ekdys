package com.benfach.ekdys.client

import java.io.IOException
import java.io.InputStream
import java.util.concurrent.CancellationException
import java.util.concurrent.Executor

/** A picker owns all parts of one selection until the channel encodes its reply. */
internal class DocumentBuffers(private val progress: (() -> Unit)? = null) {
    private val buffers = mutableListOf<ByteArray>()
    private var reading: InputStream? = null
    @Volatile private var cancelled = false

    fun checkActive() {
        if (cancelled) throw CancellationException()
    }

    fun read(input: InputStream, length: Long, limit: Int): ByteArray {
        require(limit > 0 && (length < 0 || length in 1..limit.toLong()))
        synchronized(this) {
            checkActive()
            reading = input
        }
        var buffer = ByteArray(if (length < 0) minOf(DEFAULT_BUFFER_SIZE, limit) else length.toInt())
        var used = 0
        try {
            while (!cancelled) {
                if (used == buffer.size) {
                    // Check EOF first. An exact fit does not need another allocation.
                    val extra = input.read()
                    if (extra == -1) break
                    require(length < 0 && used < limit)
                    val larger = buffer.copyOf(used + minOf(used, limit - used))
                    buffer.fill(0)
                    buffer = larger
                    buffer[used++] = extra.toByte()
                } else {
                    val count = input.read(buffer, used, buffer.size - used)
                    if (count == -1) break
                    require(count > 0)
                    used += count
                }
                progress?.invoke()
            }
            checkActive()
            require(used > 0 && (length < 0 || used.toLong() == length))
            if (used < buffer.size) {
                val exact = buffer.copyOf(used)
                buffer.fill(0)
                buffer = exact
            }
            buffers.add(buffer)
            return buffer
        } catch (error: Exception) {
            buffer.fill(0)
            throw error
        } finally {
            synchronized(this) { reading = null }
        }
    }

    // Some virtual document providers have no size metadata. Count with a
    // single fixed buffer before reopening under the same grant for admission.
    fun measure(input: InputStream): Long {
        val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
        var total = 0L
        synchronized(this) {
            checkActive()
            reading = input
        }
        try {
            while (!cancelled) {
                val count = input.read(buffer)
                checkActive()
                if (count == -1) return total
                require(count > 0 && total <= 9007199254740991L - count)
                total += count
                progress?.invoke()
            }
            throw CancellationException()
        } finally {
            buffer.fill(0)
            synchronized(this) { reading = null }
        }
    }

    // Revoke synchronously. Closing a blocked stream or signalling its provider
    // can take time, so the picker dispatches just that part off the UI thread.
    fun cancel(executor: Executor = Executor { it.run() }, cancelProvider: () -> Unit = {}) {
        val stream = synchronized(this) {
            if (cancelled) return
            cancelled = true
            reading.also { reading = null }
        }
        executor.execute {
            try {
                stream?.close()
            } catch (_: IOException) {
                // The owner also closes the descriptor when the read unwinds.
            } finally {
                cancelProvider()
            }
        }
    }

    // Called after the worker has returned, including a partial package read.
    fun clear() {
        buffers.forEach { it.fill(0) }
        buffers.clear()
    }
}
