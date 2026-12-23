package com.benfach.ekdys.client

import java.io.File
import java.io.IOException
import java.io.OutputStream
import java.security.MessageDigest

/** Check the same open file before truncating a destination and while copying. */
internal class ClientUpdatePackage(
    val file: File,
    private val bytes: Long,
    private val sha256: String,
) {
    // Only failures opening or reading the source invalidate the candidate.
    // Output errors propagate to the caller and leave the candidate available.
    private inline fun <T> source(read: () -> T): T? = try {
        read()
    } catch (_: IOException) {
        null
    } catch (_: SecurityException) {
        null
    }

    fun verify(checkActive: () -> Unit, destination: (() -> OutputStream)? = null): Boolean {
        checkActive()
        val stream = source { file.inputStream() } ?: return false
        stream.use { input ->
            val buffer = ByteArray(64 * 1024)
            fun read(output: OutputStream?): Boolean {
                val digest = MessageDigest.getInstance("SHA-256")
                var total = 0L
                while (true) {
                    checkActive()
                    val count = source { input.read(buffer) } ?: return false
                    if (count < 0) break
                    total += count
                    if (total > bytes) return false
                    digest.update(buffer, 0, count)
                    if (output != null) {
                        checkActive()
                        output.write(buffer, 0, count)
                    }
                }
                checkActive()
                return total == bytes && digest.digest().joinToString("") { "%02x".format(it) } == sha256
            }
            if (!read(null)) return false
            if (destination == null) return true
            source { input.channel.position(0) } ?: return false
            checkActive()
            destination().use { output ->
                if (!read(output)) return false
                output.flush()
            }
        }
        return true
    }
}
