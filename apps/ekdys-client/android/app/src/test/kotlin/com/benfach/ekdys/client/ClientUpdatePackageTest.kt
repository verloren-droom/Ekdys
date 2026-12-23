package com.benfach.ekdys.client

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.OutputStream
import java.security.MessageDigest
import java.util.concurrent.CancellationException
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class ClientUpdatePackageTest {
    @get:Rule val folder = TemporaryFolder()
    private val bytes = ByteArray(140_000) { it.toByte() }
    private val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
        .joinToString("") { "%02x".format(it) }

    private fun candidate() = ClientUpdatePackage(
        folder.newFile().apply { writeBytes(bytes) }, bytes.size.toLong(), digest,
    )

    @Test fun missingOrInvalidSourceNeverOpensDestination() {
        val source = candidate()
        for (data in listOf(bytes.copyOf(5), bytes + 1, ByteArray(bytes.size), null)) {
            if (data == null) assertTrue(source.file.delete()) else source.file.writeBytes(data)
            assertFalse(source.verify({}) { error("destination opened") })
        }
    }

    @Test fun aChangeBetweenVerificationAndCopyIsDetected() {
        val source = candidate()
        val output = ByteArrayOutputStream()
        assertFalse(source.verify({}) {
            source.file.writeBytes(ByteArray(bytes.size))
            output
        })
        assertEquals(bytes.size, output.size())
    }

    @Test fun cancellationClosesOutputAndStopsTheNextWrite() {
        val source = candidate()
        var cancelled = false
        var closed = false
        val output = object : ByteArrayOutputStream() {
            override fun write(block: ByteArray, offset: Int, length: Int) {
                assertFalse(cancelled)
                super.write(block, offset, length)
                cancelled = true
            }
            override fun close() { closed = true }
        }
        assertThrows(CancellationException::class.java) {
            source.verify({ if (cancelled) throw CancellationException() }) { output }
        }
        assertTrue(closed)
        assertTrue(output.size() in 1 until bytes.size)
        assertTrue(source.verify({}))
    }

    @Test fun failedDestinationAllowsSavingTheOriginalAgain() {
        val source = candidate()
        assertThrows(IOException::class.java) {
            source.verify({}) {
                object : OutputStream() {
                    override fun write(value: Int) { throw IOException("destination") }
                }
            }
        }
        val output = ByteArrayOutputStream()
        assertTrue(source.verify({}) { output })
        assertArrayEquals(bytes, output.toByteArray())
    }
}
