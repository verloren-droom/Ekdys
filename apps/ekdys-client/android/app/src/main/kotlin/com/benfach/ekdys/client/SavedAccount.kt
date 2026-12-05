package com.benfach.ekdys.client

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.DataInputStream
import java.io.File
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal class SavedAccount(context: Context) {
    private val file = AtomicFile(File(context.noBackupFilesDir, "account-session"))
    private val provider = "AndroidKeyStore"
    private val alias = "ekdys-account-session"
    private fun store() = KeyStore.getInstance(provider).apply { load(null) }

    fun token(): String {
        val bytes = ByteArray(32).also { SecureRandom().nextBytes(it) }
        return try { bytes.joinToString("") { "%02x".format(it) } } finally { bytes.fill(0) }
    }

    private data class Entry(val digest: String, val user: String, val token: String)

    fun read(digest: String): Pair<String, String>? =
        readEntry()?.takeIf { it.digest == digest }?.let { it.user to it.token }

    private fun readEntry(): Entry? {
        if (!file.baseFile.exists() && !File(file.baseFile.path + ".bak").exists()) return null
        val key = requireNotNull(store().getKey(alias, null) as? SecretKey)
        val bytes = ByteArray(193)
        DataInputStream(file.openRead()).use {
            it.readFully(bytes)
            require(it.read() == -1)
        }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, bytes, 0, 12))
        cipher.updateAAD(alias.toByteArray(Charsets.US_ASCII))
        val clear = cipher.doFinal(bytes, 12, bytes.size - 12)
        return try {
            val digest = String(clear, 0, 64, Charsets.US_ASCII)
            val user = String(clear, 64, 37, Charsets.US_ASCII)
            val token = String(clear, 101, 64, Charsets.US_ASCII)
            require(decodeHex(digest, 32) != null && user.matches(Regex("user:[0-9a-f]{32}")) && decodeHex(token, 32) != null)
            Entry(digest, user, token)
        } finally {
            clear.fill(0)
        }
    }

    fun save(digest: String, user: String, token: String): Boolean = runCatching {
        readEntry() // Validate existing custody before replacing it.
        val key = store().getKey(alias, null) as? SecretKey ?: run {
            check(!file.baseFile.exists() && !File(file.baseFile.path + ".bak").exists())
            KeyGenerator
            .getInstance(KeyProperties.KEY_ALGORITHM_AES, provider).apply {
                init(KeyGenParameterSpec.Builder(alias,
                    KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setKeySize(256)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .build())
            }.generateKey()
        }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key)
        require(cipher.iv.size == 12)
        cipher.updateAAD(alias.toByteArray(Charsets.US_ASCII))
        val clear = (digest + user + token).toByteArray(Charsets.US_ASCII)
        val sealed = try { cipher.doFinal(clear) } finally { clear.fill(0) }
        val output = file.startWrite()
        try {
            output.write(cipher.iv)
            output.write(sealed)
            file.finishWrite(output)
        } catch (error: Exception) {
            file.failWrite(output)
            throw error
        }
        true
    }.getOrDefault(false)

    fun remove(): Boolean = runCatching {
        val store = store()
        if (store.containsAlias(alias)) store.deleteEntry(alias)
        file.delete()
        !file.baseFile.exists() && !File(file.baseFile.path + ".bak").exists()
    }.getOrDefault(false)
}
