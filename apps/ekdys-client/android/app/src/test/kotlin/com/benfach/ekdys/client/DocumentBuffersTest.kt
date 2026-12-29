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

    @Test fun unknownArchiveLengthUsesOneScratchBufferAndWipesIt() {
        var scratch: ByteArray? = null
        val provider = object : ByteArrayInputStream(ByteArray(42_001) { 12 }) {
            override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
                if (scratch == null) scratch = buffer
                check(scratch === buffer && buffer.size == DEFAULT_BUFFER_SIZE)
                return super.read(buffer, offset, minOf(length, 3))
            }
        }
        assertEquals(42_001L, selection.measure(provider))
        assertArrayEquals(ByteArray(DEFAULT_BUFFER_SIZE), scratch)
    }

    @Test fun cancellingArchiveMeasurementRejectsLateEofAndWipesScratch() {
        lateinit var borrowed: ByteArray
        var closed = 0
        val provider = object : InputStream() {
            override fun read() = error("Unexpected scalar read")
            override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
                borrowed = buffer
                buffer[offset] = 9
                selection.cancel()
                selection.cancel()
                return -1
            }
            override fun close() { closed++ }
        }
        assertThrows(CancellationException::class.java) { selection.measure(provider) }
        assertEquals(1, closed)
        assertArrayEquals(ByteArray(DEFAULT_BUFFER_SIZE), borrowed)
    }

    @Test fun pluginSelectionRequiresExactPositiveChannelIntegers() {
        val large = Int.MAX_VALUE.toLong() + 42
        val request = PluginSelectionRequest.parse(mapOf("selection" to large, "timeoutMs" to 50))!!
        assertEquals(large, request.id)
        assertEquals(50L, request.timeoutMs)
        assertEquals(1L, PluginSelectionRequest.parse(mapOf("selection" to 1, "timeoutMs" to large))?.id)
        for (value in listOf(null, 0, -1L, 1.0, 3.toShort(), "1", true)) {
            assertNull(PluginSelectionRequest.parse(mapOf("selection" to value, "timeoutMs" to 50L)))
            assertNull(PluginSelectionRequest.parse(mapOf("selection" to 1L, "timeoutMs" to value)))
            assertNull(PluginSelectionRequest.positiveInteger(value))
        }
        assertNull(PluginSelectionRequest.parse(null))
        assertNull(PluginSelectionRequest.parse(mapOf("selection" to 1, "timeoutMs" to 50, "extra" to 0)))
    }

    @Test fun archiveMetadataAvoidsAnExtraProviderOpenAndRejectsInvalidSizes() {
        val known = OpenDocument("example.Tar.Gz", 42)
        assertTrue(known.isArchive)
        assertEquals(42L, known.archiveBytes { error("Unexpected probe") })
        assertTrue(OpenDocument("example.tgz", null).isArchive)
        assertFalse(OpenDocument("example.gz", 1).isArchive)
        for (size in listOf(null, -1L)) {
            var probes = 0
            val unknown = OpenDocument("example.tgz", size)
            assertEquals(42L, unknown.archiveBytes { probes++; 42 })
            assertEquals(1, probes)
            assertNull(unknown.archiveBytes { null })
        }
        for (size in listOf(0L, 9007199254740992L)) {
            assertNull(OpenDocument(null, size).archiveBytes { error("Unexpected probe") })
            assertNull(OpenDocument(null, null).archiveBytes { size })
        }
    }

    @Test fun progressExtendsTheIdleDeadlineButLateResultsCannotReviveIt() {
        var now = 100L
        val deadline = DocumentDeadline(10) { now }
        assertEquals(110L, deadline.nextCheck())
        repeat(3) {
            now += 9
            deadline.progress()
        }
        assertEquals(137L, deadline.nextCheck())
        now += 10
        assertEquals(0L, deadline.nextCheck())
        assertThrows(CancellationException::class.java) { deadline.progress() }
        assertFalse(deadline.finish())
        assertNull(deadline.nextCheck())
    }

    @Test fun completedProviderWorkDoesNotExpireWhileWaitingForUiDelivery() {
        var now = 7L
        val deadline = DocumentDeadline(10) { now }
        now += 9
        assertTrue(deadline.finish())
        now += 100
        assertNull(deadline.nextCheck())
        assertEquals(Long.MAX_VALUE, DocumentDeadline(Long.MAX_VALUE) { now }.nextCheck())
    }

    @Test fun readsAndMeasurementsRefreshOnlyWhenDataArrivesAndWipeLateBlocks() {
        for (measure in listOf(true, false)) {
            var now = 0L
            val deadline = DocumentDeadline(10) { now }
            val buffers = DocumentBuffers(deadline::progress)
            lateinit var scratch: ByteArray
            val provider = object : InputStream() {
                override fun read() = error("Unexpected scalar read")
                override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
                    scratch = buffer
                    buffer[offset] = 9
                    now += if (now < 18) 9 else 10
                    return 1
                }
            }
            assertThrows(CancellationException::class.java) {
                if (measure) buffers.measure(provider) else buffers.read(provider, -1, 30)
            }
            assertEquals(28L, now)
            assertEquals(0L, deadline.nextCheck())
            assertArrayEquals(ByteArray(scratch.size), scratch)
        }
    }

    @Test fun blockedMeasurementIsRevokedBeforeAsynchronousProviderCleanup() {
        val started = CountDownLatch(1)
        val closed = CountDownLatch(1)
        lateinit var scratch: ByteArray
        val provider = object : InputStream() {
            override fun read() = error("Unexpected scalar read")
            override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
                scratch = buffer
                buffer[offset] = 9
                started.countDown()
                check(closed.await(5, TimeUnit.SECONDS))
                return -1
            }
            override fun close() {
                closed.countDown()
                throw IOException("Disconnected")
            }
        }
        val task = FutureTask { selection.measure(provider) }
        Thread(task).start()
        try {
            assertTrue(started.await(5, TimeUnit.SECONDS))
            val cleanup = mutableListOf<Runnable>()
            var signalled = 0
            repeat(2) { selection.cancel({ cleanup.add(it) }) { signalled++ } }
            assertThrows(CancellationException::class.java) { selection.checkActive() }
            assertEquals(0, signalled)
            assertFalse(task.isDone)
            cleanup.single().run()
            assertEquals(1, signalled)
            val error = assertThrows(ExecutionException::class.java) { task.get(5, TimeUnit.SECONDS) }
            assertTrue(error.cause is CancellationException)
            assertArrayEquals(ByteArray(DEFAULT_BUFFER_SIZE), scratch)
        } finally {
            closed.countDown()
        }
    }
}
