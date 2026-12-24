package com.benfach.ekdys.client

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel.Result
import java.util.concurrent.ForkJoinPool

/** The UI thread owns the picker. Each background read borrows one selection. */
internal class DocumentPicker(private val activity: Activity, private val sources: AttachmentSources) {
    private enum class Document(val mime: String, val limit: Int = 0) {
        PLUGIN_FILE("*/*", 10 * 1024 * 1024),
        PLUGIN_FOLDER("*/*"),
        SERVER_PROFILE("application/json", 128 * 1024),
        LOCAL_IMAGE("image/*", 2 * 1024 * 1024),
        ATTACHMENT("*/*"),
        REVIEW("*/*", reviewedDocumentLimit),
    }

    private class Selection(
        val document: Document,
        val result: Result,
        val maxCount: Int,
        val manifest: Uri?,
    ) {
        var reader: DocumentReader? = null
    }

    private var pending: Selection? = null

    fun handle(call: MethodCall, result: Result): Boolean {
        when (call.method) {
            "pluginDirectorySelection" -> result.success("folder")
            "selectLocalPlugin" -> select(Document.PLUGIN_FILE, result, types = arrayOf(
                "application/gzip", "application/x-gzip", "application/json", "application/octet-stream",
            ))
            "selectLocalPluginFolder" -> select(Document.PLUGIN_FOLDER, result)
            "reviewedDocumentMode" -> result.success("copy")
            "chooseReviewedDocument" -> select(Document.REVIEW, result)
            "selectServerProfile" -> select(Document.SERVER_PROFILE, result)
            "selectAttachmentFiles" -> chooseAttachments(call.arguments, result)
            "selectLocalImage" -> {
                val animation = call.arguments as? Boolean
                if (animation == null) result.error("document_picker_invalid", null, null)
                else select(Document.LOCAL_IMAGE, result, types = if (animation) {
                    arrayOf("image/png", "image/jpeg", "image/gif")
                } else arrayOf("image/png", "image/jpeg"))
            }
            else -> return false
        }
        return true
    }

    private fun chooseAttachments(arguments: Any?, result: Result) {
        val args = arguments as? Map<*, *>
        val requested = args?.get("types") as? List<*>
        val types = requested?.filterIsInstance<String>()
        val maxCount = args?.get("maxCount") as? Int
        if (args?.size != 2 || types.isNullOrEmpty() || types.size != requested.size ||
            types.distinct().size != types.size || !attachmentMimeTypes.containsAll(types) ||
            maxCount == null || maxCount !in 1..4) {
            return result.error("local_attachment_invalid", null, null)
        }
        select(Document.ATTACHMENT, result, types.toTypedArray(), maxCount)
    }

    private fun select(
        document: Document,
        result: Result,
        types: Array<String>? = null,
        maxCount: Int = 1,
        manifest: Uri? = null,
    ) {
        if (pending != null) return result.error("document_picker_busy", null, null)
        pending = Selection(document, result, maxCount, manifest)
        try {
            val intent = if (document == Document.PLUGIN_FOLDER) {
                Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).also {
                    if (manifest != null && Build.VERSION.SDK_INT >= 26) {
                        it.putExtra(DocumentsContract.EXTRA_INITIAL_URI, manifest)
                    }
                }
            } else Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(document.mime)
            if (types != null) intent.putExtra(Intent.EXTRA_MIME_TYPES, types)
            if (maxCount > 1) intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            activity.startActivityForResult(intent, ActivityRequest.SELECT_DOCUMENT.code)
        } catch (_: Exception) {
            pending = null
            result.error("document_picker_unavailable", null, null)
        }
    }

    fun selected(request: Int, code: Int, data: Intent?): Boolean {
        if (request != ActivityRequest.SELECT_DOCUMENT.code) return false
        val selection = pending ?: return true
        if (selection.reader != null) return true
        val uri = data?.data
        if (code != Activity.RESULT_OK) {
            pending = null
            selection.result.success(null)
        } else if (selection.document == Document.ATTACHMENT) {
            attachments(selection, data)
        } else if (uri?.scheme != "content") {
            pending = null
            selection.result.success(null)
        } else {
            read(selection, uri)
        }
        return true
    }

    private fun attachments(selection: Selection, data: Intent?) {
        val clip = data?.clipData
        if (clip != null && clip.itemCount > selection.maxCount) {
            pending = null
            return selection.result.error("attachment_count_exceeded", null, null)
        }
        val uris = if (clip == null) listOfNotNull(data?.data)
            else (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
        if (uris.isEmpty() || (clip != null && uris.size != clip.itemCount) ||
            uris.any { it.scheme != "content" } || uris.distinct().size != uris.size) {
            pending = null
            return selection.result.error("local_attachment_invalid", null, null)
        }
        val reader = begin(selection)
        Thread {
            val files = uris.map { sources.describe(it, reader.signal) }
            finish(selection) { result ->
                if (files.any { it == null }) result.error("local_attachment_invalid", null, null)
                else result.success(uris.mapIndexed { index, uri -> sources.register(uri, files[index]!!) })
            }
        }.start()
    }

    private fun read(selection: Selection, uri: Uri) {
        val reader = begin(selection)
        val document = selection.document
        Thread {
            if (document == Document.PLUGIN_FILE || document == Document.PLUGIN_FOLDER) {
                val name = if (document == Document.PLUGIN_FILE) reader.displayName(uri) else "plugin.json"
                val files = when {
                    document == Document.PLUGIN_FOLDER -> reader.pluginFolder(uri, selection.manifest)
                    name?.endsWith(".tar.gz", ignoreCase = true) == true ||
                        name?.endsWith(".tgz", ignoreCase = true) == true ->
                        reader.read(uri, document.limit)?.let { mapOf("archive" to it) }
                    else -> null
                }
                finish(selection) { result ->
                    when {
                        document == Document.PLUGIN_FILE && name == "plugin.json" ->
                            select(Document.PLUGIN_FOLDER, result, manifest = uri)
                        files != null -> result.success(mapOf("name" to name, "files" to files))
                        else -> result.error("package_unreadable", null, null)
                    }
                }
            } else {
                val bytes = reader.read(uri, document.limit)
                val name = if (document == Document.REVIEW) reader.displayName(uri) else null
                finish(selection) { result ->
                    when {
                        document == Document.REVIEW && bytes == null -> result.error("document_unavailable", null, null)
                        document == Document.REVIEW -> result.success(mapOf("name" to name, "data" to bytes))
                        bytes != null -> result.success(bytes)
                        document == Document.LOCAL_IMAGE -> result.error("local_image_invalid", null, null)
                        else -> result.error("server_profile_invalid", null, null)
                    }
                }
            }
        }.start()
    }

    private fun begin(selection: Selection) =
        DocumentReader(activity.applicationContext.contentResolver).also { selection.reader = it }

    private fun finish(selection: Selection, deliver: (Result) -> Unit) {
        activity.runOnUiThread {
            try {
                if (pending !== selection) return@runOnUiThread
                pending = null
                deliver(selection.result)
            } finally {
                // The Flutter codec has copied the reply. A retired operation
                // skips delivery but owns exactly the same cleanup.
                selection.reader?.clear()
            }
        }
    }

    fun close() {
        val selection = pending ?: return
        pending = null
        selection.reader?.let { reader -> ForkJoinPool.commonPool().execute { reader.cancel() } }
        selection.result.error("document_picker_cancelled", null, null)
    }
}
