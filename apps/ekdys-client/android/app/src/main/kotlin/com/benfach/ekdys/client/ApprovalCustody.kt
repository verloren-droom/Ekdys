package com.benfach.ekdys.client

import android.content.Context
import android.os.ParcelFileDescriptor
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import android.util.Log
import java.io.DataInputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlin.concurrent.thread

internal object ApprovalCustody {
    private const val logTag = "EkdysApprovalCustody"
    private const val provider = "AndroidKeyStore"
    private const val rootAlias = "ekdys-plugin-approvals"
    private const val currentPrefix = "$rootAlias.current."
    private val domain = rootAlias.toByteArray(Charsets.US_ASCII)
    private val zeroDigest = "0".repeat(64)

    private fun keyStore() = KeyStore.getInstance(provider).apply { load(null) }

    private fun generate(alias: String): SecretKey =
        KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, provider).run {
            init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
            generateKey()
        }

    private fun current(store: KeyStore): String = store.aliases().asSequence()
        .filter { it.startsWith(currentPrefix) }.take(2).single().removePrefix(currentPrefix)
        .also { require(decodeHex(it, 32) != null) }

    @Synchronized private fun initialize(file: AtomicFile, library: File) {
        val store = keyStore()
        if (store.containsAlias(rootAlias)) {
            current(store)
            check(file.baseFile.exists() || File(file.baseFile.path + ".bak").exists())
            return
        }
        check(!file.baseFile.exists() && !File(file.baseFile.path + ".bak").exists() &&
            !File(library, "permissions").exists() && store.aliases().asSequence().none { it.startsWith(currentPrefix) })
        val key = generate(rootAlias)
        val clear = ByteArray(64).also(SecureRandom()::nextBytes)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        val sealed = try {
            cipher.init(Cipher.ENCRYPT_MODE, key)
            cipher.updateAAD(domain)
            require(cipher.iv.size == 12)
            cipher.doFinal(clear)
        } finally { clear.fill(0) }
        val output = file.startWrite()
        try {
            output.write(cipher.iv)
            output.write(sealed)
            file.finishWrite(output)
        } catch (error: Exception) {
            file.failWrite(output)
            throw error
        }
        generate(currentPrefix + zeroDigest)
    }

    private fun root(file: AtomicFile, store: KeyStore): ByteArray {
        val encrypted = ByteArray(92)
        DataInputStream(file.openRead()).use {
            it.readFully(encrypted)
            require(it.read() == -1)
        }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, store.getKey(rootAlias, null), GCMParameterSpec(128, encrypted, 0, 12))
        cipher.updateAAD(domain)
        return cipher.doFinal(encrypted, 12, encrypted.size - 12)
    }

    fun channel(context: Context, path: String): ParcelFileDescriptor {
        val library = File(context.filesDir, "plugin-library")
        require(File(path).absoluteFile == library.absoluteFile)
        check(AccountTransport.available && AccountTransport.protectInput())
        val file = AtomicFile(File(context.noBackupFilesDir, rootAlias))
        initialize(file, library)
        val pair = ParcelFileDescriptor.createSocketPair()
        thread(name = "ekdys-approval-custody", isDaemon = true) {
            pair[0].use { peer ->
                var phase = "keystore"
                try {
                    serve(peer, file) { phase = it }
                } catch (error: Exception) {
                    // Exception messages can contain paths and Keystore aliases.
                    Log.w(logTag, "Approval channel failed during $phase (${error.javaClass.simpleName})")
                }
            }
        }
        return pair[1]
    }

    private fun serve(peer: ParcelFileDescriptor, file: AtomicFile, phase: (String) -> Unit) {
        val store = keyStore()
        val input = DataInputStream(FileInputStream(peer.fileDescriptor))
        val output = FileOutputStream(peer.fileDescriptor)
        var expected: String? = null
        var pending: ByteArray? = null
        while (true) {
            phase("request")
            when (input.read()) {
                -1 -> return
                0 -> {
                    phase("selection")
                    check(pending == null)
                    val selected = current(store)
                    phase("decrypt")
                    val material = root(file, store)
                    phase("read reply")
                    try { output.write(material) } finally { material.fill(0) }
                    output.write(requireNotNull(decodeHex(selected, 32)))
                    expected = selected
                }
                1 -> {
                    phase("commit selection")
                    val bytes = ByteArray(32).also(input::readFully)
                    val next = bytes.joinToString("") { "%02x".format(it) }
                    val previous = requireNotNull(expected)
                    check(pending == null && previous != next && current(store) == previous)
                    // Two markers after an interruption fail the next selection closed.
                    generate(currentPrefix + next)
                    store.deleteEntry(currentPrefix + previous)
                    check(current(store) == next)
                    pending = bytes
                    output.write(bytes)
                }
                2 -> {
                    phase("commit receipt")
                    check(ByteArray(32).also(input::readFully).contentEquals(requireNotNull(pending)))
                    pending = null
                    expected = null
                }
                else -> error("invalid approval request")
            }
        }
    }
}
