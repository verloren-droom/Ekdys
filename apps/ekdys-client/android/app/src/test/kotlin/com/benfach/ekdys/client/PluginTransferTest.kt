package com.benfach.ekdys.client

import java.io.ByteArrayInputStream
import java.io.IOException
import java.io.InputStream
import java.util.concurrent.CancellationException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.*
import org.junit.Test

class PluginTransferTest {
    private val direct = Executor { it.run() }

    @Test fun pluginPartsOpenOnlyWhenPulledAndCloseOnTheFinalByte() {
        val events = mutableListOf<String>()
        val cursor = PluginCursor(1) { part ->
            events.add("open $part")
            object : ByteArrayInputStream(ByteArray(5) { (part * 5 + it).toByte() }) {
                override fun read(buffer: ByteArray, offset: Int, length: Int) =
                    super.read(buffer, offset, minOf(length, 1))
                override fun close() { events.add("close $part") }
            }
        }
        assertTrue(events.isEmpty())
        for (part in 0L..1L) {
            val a = ByteArray(2)
            val b = ByteArray(3)
            cursor.read(part, 5, 0, a)
            assertEquals("open $part", events.last())
            cursor.read(part, 5, 2, b)
            assertArrayEquals(ByteArray(5) { (part * 5 + it).toByte() }, a + b)
            assertEquals("close $part", events.last())
        }
        cursor.close()
        cursor.close()
        assertEquals(listOf("open 0", "close 0", "open 1", "close 1"), events)
    }

    @Test fun archiveRejectsTruncationGrowthAndReopeningWithoutKeepingAnyBytes() {
        for (length in 1..3) {
            var closed = 0
            val stream = object : ByteArrayInputStream(ByteArray(length) { 7 }) {
                override fun close() { closed++ }
            }
            val cursor = PluginCursor(-1) { stream }
            val block = ByteArray(2)
            if (length == 2) {
                cursor.read(-1, 2, 0, block)
                assertArrayEquals(byteArrayOf(7, 7), block)
            } else {
                assertThrows(IllegalStateException::class.java) { cursor.read(-1, 2, 0, block) }
                assertArrayEquals(ByteArray(2), block)
            }
            assertThrows(CancellationException::class.java) { cursor.read(-1, 2, 0, block) }
            cursor.close()
            assertEquals(1, closed)
        }
    }

    @Test fun releaseWaitsForBlockedPluginReadAndRejectsConcurrentAndLateResults() {
        val started = CountDownLatch(1)
        val closed = CountDownLatch(1)
        val resume = CountDownLatch(1)
        lateinit var partial: ByteArray
        val provider = object : InputStream() {
            override fun read() = -1
            override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
                partial = buffer
                partial[0] = 12
                started.countDown()
                check(resume.await(5, TimeUnit.SECONDS))
                return 1
            }
            override fun close() = closed.countDown()
        }
        val io = Executors.newSingleThreadExecutor()
        try {
            val transfer = PluginTransfer(PluginCursor(-1) { provider }, io)
            val replies = mutableListOf<ByteArray?>()
            transfer.pull(-1, 1, 0, 1) { replies.add(it) }
            assertTrue(started.await(5, TimeUnit.SECONDS))
            transfer.pull(-1, 1, 0, 1) { replies.add(it) }
            assertEquals(listOf<ByteArray?>(null), replies)
            val done = transfer.release()
            assertTrue(closed.await(5, TimeUnit.SECONDS))
            assertFalse(done.isDone)
            resume.countDown()
            done.get(5, TimeUnit.SECONDS)
            assertArrayEquals(ByteArray(1), partial)
            transfer.pull(-1, 1, 0, 1) { replies.add(it) }
            assertEquals(listOf<ByteArray?>(null, null, null), replies)
        } finally {
            resume.countDown()
            io.shutdownNow()
        }
    }

    @Test fun idleAndQueuedCancellationDoNotOpenTheProvider() {
        lateinit var queued: Runnable
        val cursor = PluginCursor(-1, { error("No open to cancel") }) { error("Unexpected open") }
        val input = PluginTransfer(cursor, Executor { queued = it })
        val replies = mutableListOf<ByteArray?>()
        input.pull(-1, 2, 0, 1) { replies.add(it) }
        val done = input.release()
        assertSame(done, input.release())
        assertFalse(done.isDone)
        queued.run()
        done.get(5, TimeUnit.SECONDS)
        assertEquals(listOf<ByteArray?>(null), replies)

        val idle = PluginTransfer(PluginCursor(-1) { error("Unexpected open") }, direct)
        assertTrue(idle.release().isDone)
        assertSame(idle.release(), idle.release())
    }

    @Test fun cancellingABlockedOpenClosesTheLateStreamExactlyOnce() {
        val opening = CountDownLatch(1)
        val cancelled = CountDownLatch(1)
        val resume = CountDownLatch(1)
        val cancels = AtomicInteger()
        val closes = AtomicInteger()
        val replies = mutableListOf<ByteArray?>()
        val cursor = PluginCursor(-1, { cancels.incrementAndGet(); cancelled.countDown() }) {
            opening.countDown()
            check(resume.await(5, TimeUnit.SECONDS))
            object : ByteArrayInputStream(byteArrayOf(9)) {
                override fun close() { closes.incrementAndGet() }
            }
        }
        val io = Executors.newSingleThreadExecutor()
        try {
            val input = PluginTransfer(cursor, io)
            input.pull(-1, 1, 0, 1) { replies.add(it) }
            assertTrue(opening.await(5, TimeUnit.SECONDS))
            val done = input.release()
            assertSame(done, input.release())
            assertTrue(cancelled.await(5, TimeUnit.SECONDS))
            assertFalse(done.isDone)
            resume.countDown()
            done.get(5, TimeUnit.SECONDS)
            assertEquals(listOf<ByteArray?>(null), replies)
            assertEquals(1, cancels.get())
            assertEquals(1, closes.get())
        } finally {
            resume.countDown()
            io.shutdownNow()
        }
    }

    @Test fun releaseDoesNotBlockBehindAReplyAndWaitsForItsWipe() {
        val delivering = CountDownLatch(1)
        val resume = CountDownLatch(1)
        val io = Executors.newSingleThreadExecutor()
        val caller = Executors.newSingleThreadExecutor()
        val cursor = PluginCursor(-1) { byteArrayOf(1, 2).inputStream() }
        val transfer = PluginTransfer(cursor, io)
        lateinit var borrowed: ByteArray
        try {
            transfer.pull(-1, 2, 0, 1) {
                borrowed = requireNotNull(it)
                delivering.countDown()
                check(resume.await(5, TimeUnit.SECONDS))
            }
            assertTrue(delivering.await(5, TimeUnit.SECONDS))
            val done = caller.submit(transfer::release).get(5, TimeUnit.SECONDS)
            assertSame(done, transfer.release())
            assertFalse(done.isDone)
            assertArrayEquals(byteArrayOf(1), borrowed)
            resume.countDown()
            done.get(5, TimeUnit.SECONDS)
            assertArrayEquals(ByteArray(1), borrowed)
        } finally {
            resume.countDown()
            caller.shutdownNow()
            io.shutdownNow()
        }
    }

    @Test fun failedReplyWipesAndRetiresTheGrantWithoutAnotherReply() {
        val closes = AtomicInteger()
        val retired = CountDownLatch(1)
        var replies = 0
        lateinit var borrowed: ByteArray
        val cursor = PluginCursor(-1) {
            object : ByteArrayInputStream(byteArrayOf(3, 4)) {
                override fun close() { closes.incrementAndGet() }
            }
        }
        val input = PluginTransfer(cursor, direct) { retired.countDown() }
        input.pull(-1, 2, 0, 1) {
            replies++
            borrowed = requireNotNull(it)
            throw IllegalStateException("detached")
        }
        assertTrue(retired.await(5, TimeUnit.SECONDS))
        assertEquals(1, replies)
        assertEquals(1, closes.get())
        assertArrayEquals(ByteArray(1), borrowed)
        input.pull(-1, 2, 1, 1) { assertNull(it) }
    }

    @Test fun rejectedWorkAndReadFailureRetireWithoutLeavingAPendingRequest() {
        for (io in listOf(Executor { throw RejectedExecutionException() }, direct)) {
            var retired = 0
            val input = PluginTransfer(PluginCursor(-1) { throw IOException() }, io) { retired++ }
            val replies = mutableListOf<ByteArray?>()
            input.pull(-1, 1, 0, 1) { replies.add(it) }
            assertEquals(listOf<ByteArray?>(null), replies)
            assertEquals(1, retired)
            assertTrue(input.release().isDone)
            assertEquals(1, retired)
        }
    }

    @Test fun finalPartAutomaticallyRetiresTheTransferAfterDelivery() {
        var retired = 0
        val input = PluginTransfer(PluginCursor(1) { byteArrayOf(it.toByte()).inputStream() }, direct) {
            retired++
        }
        for (part in 0L..1L) {
            input.pull(part, 1, 0, 1) {
                assertEquals(0, retired)
                assertArrayEquals(byteArrayOf(part.toByte()), it)
            }
        }
        assertEquals(1, retired)
        assertTrue(input.release().isDone)
        assertEquals(1, retired)
    }

    @Test fun providerCloseFailureIsVisibleToAllReleaseCallers() {
        val cursor = PluginCursor(-1) {
            object : ByteArrayInputStream(byteArrayOf(1, 2)) {
                override fun close() { throw IOException() }
            }
        }
        val input = PluginTransfer(cursor, direct)
        input.pull(-1, 2, 0, 1) { assertArrayEquals(byteArrayOf(1), it) }
        val done = input.release()
        assertSame(done, input.release())
        val error = assertThrows(ExecutionException::class.java) { done.get(5, TimeUnit.SECONDS) }
        assertTrue(error.cause is IOException)
    }

    @Test fun nextPullMayStartAsSoonAsThePreviousReplyIsCopied() {
        val input = PluginTransfer(PluginCursor(-1) { byteArrayOf(1, 2).inputStream() }, direct)
        lateinit var first: ByteArray
        lateinit var second: ByteArray
        input.pull(-1, 2, 0, 1) { bytes ->
            first = requireNotNull(bytes)
            input.pull(-1, 2, 1, 1) {
                second = requireNotNull(it)
                assertArrayEquals(byteArrayOf(2), second)
            }
            assertArrayEquals(byteArrayOf(1), first)
            assertArrayEquals(ByteArray(1), second)
            assertFalse(input.release().isDone)
        }
        assertTrue(input.release().isDone)
        assertArrayEquals(ByteArray(1), first)
    }
}
