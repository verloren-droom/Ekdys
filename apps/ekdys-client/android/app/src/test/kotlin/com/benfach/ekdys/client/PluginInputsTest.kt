package com.benfach.ekdys.client

import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.ByteArrayInputStream
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Test

class PluginInputsTest {
    private val pools = mutableListOf<ExecutorService>()
    private val inputs = PluginInputs { Executors.newCachedThreadPool().also(pools::add) }

    private fun select(cursor: PluginCursor): Long {
        var token = 0L
        inputs.deliver(PluginInputs.Selection(mapOf("archiveBytes" to 2L), cursor)) {
            token = it["pluginInput"] as Long
        }
        return token
    }

    private fun invoke(method: String, arguments: Any): CompletableFuture<Any?> {
        val value = CompletableFuture<Any?>()
        val result = object : MethodChannel.Result {
            override fun success(result: Any?) {
                value.complete(if (result is ByteArray) result.copyOf() else result)
            }
            override fun error(code: String, message: String?, details: Any?) {
                value.complete(code)
            }
            override fun notImplemented() = fail()
        }
        assertTrue(inputs.handle(MethodCall(method, arguments), result))
        return value
    }

    @Test fun scriptOnlyAndUndeliverableSelectionsLeaveNoWorkersOrGrants() {
        inputs.deliver(PluginInputs.Selection(mapOf("source" to byteArrayOf(7)))) {
            assertFalse("pluginInput" in it)
        }
        assertTrue(pools.isEmpty())
        val cursor = PluginCursor(-1) { error("Unexpected read") }
        inputs.deliver(PluginInputs.Selection(emptyMap(), cursor)) { throw IllegalStateException("detached") }
        assertTrue(cursor.closed)
        assertTrue(pools.single().isShutdown)
    }

    @Test fun workersAreSharedOnlyWhileGrantsAreLiveAndRecreatedOnDemand() {
        val a = select(PluginCursor(-1) { byteArrayOf(3, 4).inputStream() })
        val b = select(PluginCursor(-1) { byteArrayOf(5, 6).inputStream() })
        val pool = pools.single()
        assertNull(invoke("releasePluginInput", a).get(5, TimeUnit.SECONDS))
        assertFalse(pool.isShutdown)
        val read = invoke("readPluginInput", listOf(b, -1, 2, 0, 2))
        assertArrayEquals(byteArrayOf(5, 6), read.get(5, TimeUnit.SECONDS) as ByteArray)
        assertTrue(pool.awaitTermination(5, TimeUnit.SECONDS))
        val cursor = PluginCursor(-1) { error("Unexpected read") }
        select(cursor)
        assertEquals(2, pools.size)
        inputs.close()
        inputs.close()
        assertTrue(cursor.closed)
        assertTrue(pools.last().isShutdown)
        assertThrows(IllegalStateException::class.java) { select(cursor) }
    }

    @Test fun repeatedReleaseCallsWaitForTheSameProviderBeforeAcknowledging() {
        val started = CountDownLatch(1)
        val resume = CountDownLatch(1)
        val cursor = PluginCursor(-1) {
            object : ByteArrayInputStream(byteArrayOf(1, 2)) {
                override fun close() {
                    started.countDown()
                    check(resume.await(5, TimeUnit.SECONDS))
                }
            }
        }
        try {
            val token = select(cursor)
            val read = invoke("readPluginInput", listOf(token, -1, 2, 0, 1))
            assertArrayEquals(byteArrayOf(1), read.get(5, TimeUnit.SECONDS) as ByteArray)
            val first = invoke("releasePluginInput", token)
            assertTrue(started.await(5, TimeUnit.SECONDS))
            val second = invoke("releasePluginInput", token)
            assertFalse(first.isDone)
            assertFalse(second.isDone)
            resume.countDown()
            assertNull(first.get(5, TimeUnit.SECONDS))
            assertNull(second.get(5, TimeUnit.SECONDS))
            assertTrue(pools.single().awaitTermination(5, TimeUnit.SECONDS))
        } finally {
            resume.countDown()
            inputs.close()
        }
    }

    @Test fun malformedBlockArgumentsDoNotReachTheProvider() {
        val token = select(PluginCursor(-1) { error("Unexpected read") })
        for (fields in listOf(listOf(token, -1, 2, 0, 1.1), listOf(token, -1, 2, 0, 0),
            listOf(token, -1, 2, 0, 256 * 1024 + 1), listOf(token, -1, 2, 0))) {
            val read = invoke("readPluginInput", fields)
            assertEquals("package_unreadable", read.get(5, TimeUnit.SECONDS))
        }
        inputs.close()
    }
}
