package com.benfach.ekdys.client

import android.os.MessageQueue
import android.os.MessageQueue.OnFileDescriptorEventListener.EVENT_ERROR
import android.os.ParcelFileDescriptor
import android.system.Os
import android.system.OsConstants
import android.system.StructPollfd
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.FileInputStream
import java.io.FileOutputStream
import java.security.SecureRandom
import java.util.concurrent.TimeUnit
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.spec.IvParameterSpec
import javax.crypto.spec.SecretKeySpec
import org.json.JSONObject

internal object AccountTransport {
    val available = runCatching { System.loadLibrary("ekdys_account") }.isSuccess
    external fun protectInput(): Boolean
    fun spawn(cli: String, selection: String, mode: Int, input: Int, output: Int, keeper: Int): Int {
        val temporary = System.getProperty("java.io.tmpdir")?.takeIf { it.startsWith('/') } ?: return -1
        return startChild(cli, selection, mode, input, output, keeper, "TMPDIR=$temporary")
    }
    private external fun startChild(cli: String, selection: String, mode: Int, input: Int, output: Int, keeper: Int, temporary: String): Int
    external fun awaitExit(pid: Int): Boolean
    /** Reap the direct child. Signal exits use shell status; -1 marks a wait failure. */
    external fun collectExit(pid: Int): Int
}

internal fun decodeHex(text: CharSequence, bytes: Int): ByteArray? {
    if (text.length != bytes * 2) return null
    val result = ByteArray(bytes)
    for (i in result.indices) {
        fun nibble(c: Char) = when (c) {
            in '0'..'9' -> c - '0'
            in 'a'..'f' -> c - 'a' + 10
            else -> -1
        }
        val high = nibble(text[i * 2])
        val low = nibble(text[i * 2 + 1])
        if (high < 0 || low < 0) {
            result.fill(0)
            return null
        }
        result[i] = (high * 16 + low).toByte()
    }
    return result
}

internal enum class AccountOperation(val mode: Int) { ACCOUNT(0), REGISTRATION(1), MANAGEMENT(3) }
internal enum class RegistrationCodePrompt { SENT, DELIVERY_UNKNOWN, RETRY }

/** Each main-loop registration expires independently, even when a switch restores the same session. */
internal class AccountExitWatch(private val unregister: () -> Unit, onExit: () -> Unit) : AutoCloseable {
    private var callback: (() -> Unit)? = onExit

    override fun close() {
        if (callback == null) return
        callback = null
        unregister()
    }

    fun disconnected() {
        val notify = callback ?: return
        close()
        notify()
    }
}

/** Owns an anonymous same-UID socketpair and a direct CLI child. */
internal class AndroidAccountSession(cli: String, digest: String, operation: AccountOperation, keeper: ParcelFileDescriptor? = null) {
    companion object {
        private const val AVATAR_FRAME = 2 + 64 * 64 * 4
        private const val AVATAR_MAX = 7 * AVATAR_FRAME

        fun acceptsAvatar(size: Int) =
            size in AVATAR_FRAME..AVATAR_MAX && size % AVATAR_FRAME == 0

    }
    private val binding = requireNotNull(decodeHex(digest, 32))
    private val root = ByteArray(32).also(SecureRandom()::nextBytes)
    private val socket: ParcelFileDescriptor
    private val child: Int
    init {
        val pair = ParcelFileDescriptor.createSocketPair()
        socket = pair[0]
        try {
            child = pair[1].use {
                AccountTransport.spawn(cli, digest, operation.mode, it.fd, -1, keeper?.fd ?: -1)
            }
            check(child > 0)
        } catch (error: Throwable) {
            socket.close()
            root.fill(0)
            throw error
        }
    }
    private val input = DataInputStream(FileInputStream(socket.fileDescriptor))
    private val output = DataOutputStream(FileOutputStream(socket.fileDescriptor))
    private var finished = false

    fun bootstrap() {
        output.write(root)
        output.flush()
    }

    @Synchronized
    fun cancel() {
        if (!finished) runCatching { Os.shutdown(socket.fileDescriptor, OsConstants.SHUT_RDWR) }
    }

    fun watchExit(queue: MessageQueue, onExit: () -> Unit): AccountExitWatch {
        val fd = socket.fileDescriptor
        val watch = AccountExitWatch({ queue.removeOnFileDescriptorEventListener(fd) }, onExit)
        // The I/O executor alone reads replies and reaps the child.
        queue.addOnFileDescriptorEventListener(fd, EVENT_ERROR) { _, _ ->
            watch.disconnected()
            0
        }
        return watch
    }

    @Synchronized
    fun hasEnded(): Boolean {
        if (finished) return true
        return runCatching {
            val descriptor = StructPollfd().apply {
                fd = socket.fileDescriptor
                events = 0
            }
            Os.poll(arrayOf(descriptor), 0) > 0
        }.getOrDefault(true)
    }

    fun join(): Boolean {
        val status = AccountTransport.collectExit(child)
        synchronized(this) {
            finished = true
            try { socket.close() } finally { root.fill(0) }
        }
        return status == 0
    }

    private fun cipher(mode: Int, tag: Byte, salt: ByteArray): Cipher {
        val context = "Ekdys server local configuration\u0000\u0001".toByteArray() +
            byteArrayOf(tag) + binding
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(salt, "HmacSHA256"))
        val extracted = mac.doFinal(root)
        try {
            mac.init(SecretKeySpec(extracted, "HmacSHA256"))
            mac.update(context)
            val key = mac.doFinal(byteArrayOf(1))
            try {
                return Cipher.getInstance("ChaCha20/Poly1305/NoPadding").apply {
                    init(mode, SecretKeySpec(key, "ChaCha20"), IvParameterSpec(ByteArray(12)))
                    updateAAD(context)
                    updateAAD(salt)
                }
            } finally {
                key.fill(0)
            }
        } finally {
            extracted.fill(0)
        }
    }

    fun request(fields: JSONObject, pixels: ByteArray? = null): JSONObject {
        sendJSON(fields)
        if (pixels != null) {
            require(acceptsAvatar(pixels.size))
            send(pixels)
        }
        val maxPlainBytes = when (fields.optString("operation")) {
            "workspace" -> 16384 + 1024
            "announcement" -> 4094 + 1024
            else -> 4096
        }
        return reply(2, maxPlainBytes).second
    }

    fun manage(request: JSONObject, authority: String, deployment: String, submitting: (() -> Unit)?): JSONObject {
        sendJSON(request)
        val (tag, receipt) = reply()
        if (tag == 2) return receipt
        val confirmation = receipt.getString("confirmation")
        require(receipt.length() == 5 && receipt.getString("state") == "confirmation-required" &&
            receipt.getString("instance") == authority && receipt.getString("deployment") == deployment &&
            decodeHex(confirmation, 32) != null &&
            requireNotNull(io.flutter.plugin.common.JSONUtil.unwrap(receipt.get("action"))) ==
                io.flutter.plugin.common.JSONUtil.unwrap(request.get("action")))
        requireNotNull(submitting).invoke()
        sendJSON(JSONObject().put("confirmation", confirmation))
        return reply(2).second
    }

    fun replacementPassword(user: String): String {
        val value = reply(2).second
        val password = value.getString("password")
        require(value.length() == 7 && value.getString("state") == "committed" &&
            value.getString("id") == user && value.getString("role") == "user" &&
            value.getBoolean("revokesAllDevices") && value.getLong("revision") > 0 &&
            decodeHex(value.getString("recordHash"), 32) != null && decodeHex(password, 32) != null)
        return password
    }

    fun register(
        fields: JSONObject, code: (RegistrationCodePrompt, Long) -> String?, confirm: () -> Boolean, submitted: () -> Unit,
        newPassword: () -> String? = { null },
    ): JSONObject? {
        sendJSON(fields)
        val (tag, initial) = reply()
        if (tag == 2) return initial
        val submission = initial.getString("submission")
        val remaining = initial.getInt("remainingMs")
        require(initial.length() == 3 && initial.getString("state") == "verification-required" &&
            submission in setOf("accepted", "unknown") && remaining in 1..300_000)
        val expires = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(remaining.toLong())
        var prompt = if (submission == "unknown") RegistrationCodePrompt.DELIVERY_UNKNOWN else RegistrationCodePrompt.SENT
        val prepared: JSONObject
        while (true) {
            val verification = code(prompt, expires)
            if (verification == null) {
                if (System.nanoTime() < expires) sendJSON(JSONObject())
                return null
            }
            val answer = JSONObject().put("code", verification)
            newPassword()?.let { answer.put("newPassword", it) }
            sendJSON(answer)
            val (responseTag, response) = reply()
            if (responseTag == 2) {
                val state = response.getString("state")
                require(response.length() == 1 && (state == "verification-ended" ||
                    state == "mailbox-in-use" && !fields.getBoolean("recover")))
                return response
            }
            if (response.length() == 1 && response.getString("state") == "verification-retry") {
                prompt = RegistrationCodePrompt.RETRY
                continue
            }
            prepared = response
            break
        }
        val hash = prepared.getString("recordHash")
        val revision = prepared.getLong("revision")
        require(prepared.length() == 3 && prepared.getString("state") == "prepared" &&
            hash.length == 64 && hash.all { it in '0'..'9' || it in 'a'..'f' } && revision > 0)
        if (!confirm()) {
            sendJSON(JSONObject())
            return null
        }
        submitted()
        sendJSON(JSONObject().put("record_hash", hash))
        return reply(2).second.also {
            require(it.getString("recordHash") == hash && it.getLong("revision") == revision)
        }
    }

    private fun sendJSON(fields: JSONObject) {
        val plain = fields.toString().toByteArray()
        try {
            send(plain)
        } finally {
            plain.fill(0)
        }
    }

    private fun send(plain: ByteArray) {
        require(plain.size in 1..131072)
        val salt = ByteArray(32).also(SecureRandom()::nextBytes)
        val envelope = cipher(Cipher.ENCRYPT_MODE, 0, salt).doFinal(plain)
        output.writeInt(salt.size + envelope.size)
        output.write(salt)
        output.write(envelope)
        output.flush()
    }

    private fun reply(expected: Int? = null, maxPlainBytes: Int = 4096): Pair<Int, JSONObject> {
        val tag = input.readUnsignedByte()
        require(tag in 1..2 && (expected == null || tag == expected))
        val plain = openEnvelope(49..(maxPlainBytes + 48), tag.toByte())
        try {
            return tag to JSONObject(plain.toString(Charsets.UTF_8))
        } finally {
            plain.fill(0)
        }
    }

    fun avatarPixels(): ByteArray {
        require(input.readUnsignedByte() == 2)
        return openEnvelope((AVATAR_FRAME + 48)..(AVATAR_MAX + 48), 2).also {
            require(acceptsAvatar(it.size))
        }
    }

    private fun openEnvelope(sizes: IntRange, tag: Byte): ByteArray {
        val size = input.readInt()
        require(size in sizes)
        val salt = ByteArray(32).also { input.readFully(it) }
        val encrypted = ByteArray(size - salt.size).also { input.readFully(it) }
        return cipher(Cipher.DECRYPT_MODE, tag, salt).doFinal(encrypted)
    }
}
