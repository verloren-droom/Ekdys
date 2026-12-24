package com.benfach.ekdys.client

import android.content.ContentResolver
import android.net.Uri
import android.os.CancellationSignal
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import org.json.JSONObject

/** Access is scoped to the system grant for one picker result. */
internal class DocumentReader(private val resolver: ContentResolver) {
    val signal = CancellationSignal()
    private val buffers = DocumentBuffers()

    fun cancel() {
        try {
            signal.cancel()
        } finally {
            buffers.cancel()
        }
    }

    fun clear() = buffers.clear()

    fun displayName(uri: Uri): String? = try {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null, signal)?.use {
            if (it.moveToFirst()) it.getString(0)?.takeIf { name -> name.length in 1..64 } else null
        }
    } catch (_: Exception) {
        null
    }

    fun read(uri: Uri, limit: Int): ByteArray? = try {
        resolver.openAssetFileDescriptor(uri, "r", signal)?.use { file ->
            val length = file.length
            file.createInputStream().use { buffers.read(it, length, limit) }
        }
    } catch (_: Exception) {
        null
    }

    fun pluginFolder(uri: Uri, selectedManifest: Uri?): Map<String, ByteArray>? {
        try {
            val document = DocumentsContract.getTreeDocumentId(uri)
            val children = DocumentsContract.buildChildDocumentsUriUsingTree(uri, document)
            val names = setOf("plugin.json", "plugin.js", "plugin.lua", "resources.bin")
            val files = mutableMapOf<String, Uri>()
            val columns = arrayOf(
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
            )
            resolver.query(children, columns, null, null, null, signal)?.use { rows ->
                while (rows.moveToNext()) {
                    signal.throwIfCanceled()
                    val name = rows.getString(0)
                    if (name !in names) continue
                    if (rows.getString(2) == DocumentsContract.Document.MIME_TYPE_DIR || name in files) return null
                    files[name] = DocumentsContract.buildDocumentUriUsingTree(uri, rows.getString(1))
                }
            } ?: return null
            val manifestUri = files["plugin.json"] ?: return null
            if (selectedManifest != null &&
                (manifestUri.authority != selectedManifest.authority ||
                    DocumentsContract.getDocumentId(manifestUri) != DocumentsContract.getDocumentId(selectedManifest))) {
                return null
            }
            val manifest = read(manifestUri, 16 * 1024) ?: return null
            val main = JSONObject(manifest.decodeToString(throwOnInvalidSequence = true)).optString("main")
            if (main != "plugin.js" && main != "plugin.lua") return null
            val source = files[main]?.let { read(it, 1024 * 1024) } ?: return null
            return buildMap {
                put("manifest", manifest)
                put("source", source)
                files["resources.bin"]?.let { put("resources", read(it, 8 * 1024 * 1024) ?: return null) }
            }
        } catch (_: Exception) {
            return null
        }
    }
}
