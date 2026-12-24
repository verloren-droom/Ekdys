package com.benfach.ekdys.client

import java.io.IOException
import java.io.InputStream
import java.util.concurrent.CancellationException

/** A picker owns all parts of one selection until the channel encodes its reply. */
internal class DocumentBuffers {
    private val buffers = mutableListOf<ByteArray>()
    private var reading: InputStream? = null
    @Volatile private var cancelled = false

    fun read(input: InputStream, length: Long, limit: Int): ByteArray {
        require(limit > 0 && (length < 0 || length in 1..limit.toLong()))
        synchronized(this) {
            if (cancelled) throw CancellationException()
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
            }
            if (cancelled) throw CancellationException()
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

    // Called off the UI thread. A provider may be blocking inside read().
    fun cancel() {
        val stream = synchronized(this) {
            cancelled = true
            reading
        }
        try {
            stream?.close()
        } catch (_: IOException) {
            // The owner also closes the descriptor when the read unwinds.
        }
    }

    // Called after the worker has returned, including a partial package read.
    fun clear() {
        buffers.forEach { it.fill(0) }
        buffers.clear()
    }
}
