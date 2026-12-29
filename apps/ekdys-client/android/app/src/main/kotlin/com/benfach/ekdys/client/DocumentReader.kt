package com.benfach.ekdys.client

import android.content.ContentResolver
import android.database.Cursor
import android.net.Uri
import android.os.CancellationSignal
import android.os.SystemClock
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import org.json.JSONObject
import java.util.concurrent.CancellationException
import java.util.concurrent.ForkJoinPool

/** One idle deadline for the selection, independent of the number of chunks. */
internal class DocumentDeadline(
    private val timeoutMs: Long,
    private val now: () -> Long = SystemClock::uptimeMillis,
) {
    private fun expires(time: Long) = time + minOf(timeoutMs, Long.MAX_VALUE - time)
    private var deadline = expires(now())
    private var finished = false

    // Absolute uptime for Handler.postAtTime. Zero means expired, null means
    // the worker has finished and only delivery on the UI thread remains.
    @Synchronized fun nextCheck(): Long? = when {
        finished -> null
        now() >= deadline -> 0L
        else -> deadline
    }

    @Synchronized fun progress() {
        val time = now()
        if (time >= deadline) throw CancellationException()
        deadline = expires(time)
    }

    @Synchronized fun finish(): Boolean {
        finished = true
        return now() < deadline
    }
}

internal class OpenDocument(val name: String?, private val size: Long?) {
    val isArchive get() = name?.endsWith(".tar.gz", ignoreCase = true) == true ||
        name?.endsWith(".tgz", ignoreCase = true) == true

    fun archiveBytes(measure: () -> Long?): Long? =
        (size?.takeIf { it >= 0 } ?: measure())?.takeIf { it in 1..9007199254740991L }
}

/** Access is scoped to the system grant for one picker result. */
internal class DocumentReader(
    private val resolver: ContentResolver,
    val deadline: DocumentDeadline? = null,
) {
    val signal = CancellationSignal()
    private val buffers = DocumentBuffers(deadline?.let { it::progress })

    fun cancel() = buffers.cancel(ForkJoinPool.commonPool(), signal::cancel)

    fun clear() = buffers.clear()

    private fun advanced() {
        buffers.checkActive()
        deadline?.progress()
    }

    fun describe(uri: Uri, includeSize: Boolean = false): OpenDocument? = try {
        buffers.checkActive()
        val columns = if (includeSize) arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
            else arrayOf(OpenableColumns.DISPLAY_NAME)
        resolver.query(uri, columns, null, null, null, signal)?.use { rows ->
            advanced()
            if (!rows.moveToFirst()) return null
            val name = rows.getString(rows.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME))
            val size = if (includeSize) rows.getColumnIndex(OpenableColumns.SIZE) else -1
            val bytes = if (size >= 0 && !rows.isNull(size)) rows.getLong(size) else null
            advanced()
            OpenDocument(name?.takeIf { it.length in 1..64 }, bytes)
        }
    } catch (_: Exception) {
        null
    }

    fun read(uri: Uri, limit: Int): ByteArray? = try {
        buffers.checkActive()
        resolver.openAssetFileDescriptor(uri, "r", signal)?.use { file ->
            advanced()
            val length = file.length
            file.createInputStream().use { buffers.read(it, length, limit) }
        }
    } catch (_: Exception) {
        null
    }

    fun pluginArchive(uri: Uri, document: OpenDocument): PluginInputs.Selection? {
        return try {
            buffers.checkActive()
            val length = document.archiveBytes {
                resolver.openAssetFileDescriptor(uri, "r", signal)?.use { file ->
                    advanced()
                    val size = file.length
                    if (size >= 0) size else file.createInputStream().use { buffers.measure(it) }
                }
            } ?: return null
            buffers.checkActive()
            PluginInputs.Selection(mapOf("archiveBytes" to length), resolver.pluginCursor(mapOf(-1L to uri)))
        } catch (_: Exception) {
            null
        }
    }

    fun pluginFolder(uri: Uri, selectedManifest: Uri?): PluginInputs.Selection? {
        try {
            buffers.checkActive()
            val document = DocumentsContract.getTreeDocumentId(uri)
            val children = DocumentsContract.buildChildDocumentsUriUsingTree(uri, document)
            val columns = arrayOf(
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
            )
            val childrenCursor = resolver.query(children, columns, null, null, null, signal) ?: return null
            return childrenCursor.use { rows ->
                advanced()
                val directory = PluginDirectory<Uri>()
                while (rows.nextEntry()) {
                    directory.entry(rows.getString(0) ?: continue) { rows.document(uri) }
                }
                val manifestUri = directory.manifest ?: return null
                if (selectedManifest != null &&
                    (manifestUri.authority != selectedManifest.authority ||
                        DocumentsContract.getDocumentId(manifestUri) != DocumentsContract.getDocumentId(selectedManifest))) {
                    return null
                }
                val manifest = read(manifestUri, 16 * 1024) ?: return null
                val metadata = JSONObject(manifest.decodeToString(throwOnInvalidSequence = true))
                val main = directory.source(metadata.getString("main")) ?: return null
                val resources = metadata.optJSONArray("resources")
                val count = if (resources == null || resources.length() == 0) 0L else {
                    val pack = metadata.getJSONObject("resourcePacks").getLong("bytes")
                    PluginDirectory.packCount(resources.length(), pack) { index ->
                        resources.getJSONObject(index).getLong("bytes")
                    }
                }
                if (count > 0) {
                    // Reuse this query. No resource IDs are retained for a script-only selection.
                    buffers.checkActive()
                    rows.moveToPosition(-1)
                    while (rows.nextEntry()) {
                        directory.pack(rows.getString(0) ?: continue, count) { rows.document(uri) }
                    }
                }
                val parts = directory.parts(count)
                val source = read(main, 1024 * 1024) ?: return null
                val cursor = if (parts.isEmpty()) null else resolver.pluginCursor(parts)
                PluginInputs.Selection(mapOf("manifest" to manifest, "source" to source), cursor)
            }
        } catch (_: Exception) {
            return null
        }
    }

    private fun Cursor.nextEntry(): Boolean {
        buffers.checkActive()
        if (!moveToNext()) return false
        advanced()
        return true
    }

    private fun Cursor.document(tree: Uri): Uri? {
        if (getString(2) == DocumentsContract.Document.MIME_TYPE_DIR) return null
        return DocumentsContract.buildDocumentUriUsingTree(tree, getString(1) ?: return null)
    }
}
