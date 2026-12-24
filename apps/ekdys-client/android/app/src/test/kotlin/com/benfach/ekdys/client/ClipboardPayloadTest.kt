package com.benfach.ekdys.client

import org.junit.Assert.*
import org.junit.Test

class ClipboardPayloadTest {
    @Test fun deliveryBorrowsTheOriginalBufferUntilEncodingEnds() {
        for (label in listOf(null, "é".repeat(32))) {
            val data = ByteArray(clipboardAttachmentLimit) { 7 }
            assertTrue(useClipboardPayload(data, label) { bytes, name ->
                assertSame(data, bytes)
                assertEquals(label, name)
                assertTrue(bytes.all { it == 7.toByte() })
                true
            })
            assertTrue(data.all { it == 0.toByte() })
        }
    }

    @Test fun rejectsInvalidNamesAndLengthsAndWipesTheirContents() {
        for ((size, name) in listOf(0 to null, clipboardAttachmentLimit + 1 to "a",
            1 to "", 2 to "é".repeat(33), 3 to 7)) {
            val data = ByteArray(size) { 7 }
            assertFalse(useClipboardPayload(data, name) { _, _ -> error("invalid payload delivered") })
            assertTrue(data.all { it == 0.toByte() })
        }
    }

    @Test fun rejectionAndEncoderFailureStillReleaseTheCopy() {
        val refused = byteArrayOf(1)
        assertFalse(useClipboardPayload(refused, null) { _, _ -> false })
        assertArrayEquals(byteArrayOf(0), refused)
        val failed = byteArrayOf(2)
        assertThrows(IllegalStateException::class.java) {
            useClipboardPayload(failed, "x") { _, _ -> error("encoder interrupted") }
        }
        assertArrayEquals(byteArrayOf(0), failed)
    }
}
