package com.benfach.ekdys.client

import java.io.ByteArrayInputStream
import java.io.IOException
import java.io.InputStream
import java.util.concurrent.CancellationException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutionException
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Test

class DocumentBuffersTest {
    private val selection = DocumentBuffers()

    @Test fun knownAndUnknownSizesSupportShortReadsThroughTheExactLimit() {
        for (size in listOf(1, DEFAULT_BUFFER_SIZE, DEFAULT_BUFFER_SIZE + 1, 40_001)) {
            val data = ByteArray(size) { (it + 1).toByte() }
            for (length in listOf(-1L, size.toLong())) {
                val input = object : ByteArrayInputStream(data) {
                    override fun read(buffer: ByteArray, offset: Int, length: Int): Int =
                        super.read(buffer, offset, minOf(length, 3))
                }
                val bytes = selection.read(input, length, size)
                assertArrayEquals(data, bytes)
                selection.clear()
                assertTrue(bytes.all { it == 0.toByte() })
            }
        }
    }

    @Test fun rejectsEmptyTruncatedGrowingOrOverBudgetDocuments() {
        for ((length, size) in listOf(0L to 0, -1L to 0, 3L to 2, 2L to 3, -1L to 5, Long.MAX_VALUE to 1)) {
            assertThrows(IllegalArgumentException::class.java) {
                selection.read(ByteArray(size).inputStream(), length, 4)
            }
        }
    }

    @Test fun partialFailureClearsUnfinishedAndEarlierPackageParts() {
        val manifest = selection.read(byteArrayOf(1, 2).inputStream(), 2, 10)
        val source = selection.read(byteArrayOf(3, 4).inputStream(), -1, 10)
        lateinit var partial: ByteArray
        val failed = object : InputStream() {
            override fun read(): Int = error("Unexpected scalar read")
            override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
                partial = buffer
                partial[0] = 5
                throw IOException()
            }
        }
        assertThrows(IOException::class.java) { selection.read(failed, -1, 10) }
        assertEquals(0, partial[0].toInt())
        selection.clear()
        selection.clear()
        assertArrayEquals(ByteArray(2), manifest)
        assertArrayEquals(ByteArray(2), source)
    }

    @Test fun cancellationUnblocksTheProviderAndRefusesFurtherReads() {
        val started = CountDownLatch(1)
        val closed = CountDownLatch(1)
        lateinit var partial: ByteArray
        val provider = object : InputStream() {
            override fun read(): Int = error("Unexpected scalar read")
            override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
                partial = buffer
                partial[0] = 7
                started.countDown()
                check(closed.await(5, TimeUnit.SECONDS))
                return 1
            }
            override fun close() = closed.countDown()
        }
        val task = FutureTask { selection.read(provider, -1, 10) }
        Thread(task).start()
        assertTrue(started.await(5, TimeUnit.SECONDS))
        selection.cancel()
        val error = assertThrows(ExecutionException::class.java) { task.get(5, TimeUnit.SECONDS) }
        assertTrue(error.cause is CancellationException)
        assertEquals(0, partial[0].toInt())
        assertThrows(CancellationException::class.java) {
            selection.read(byteArrayOf(1).inputStream(), 1, 10)
        }
        selection.clear()
    }
}
