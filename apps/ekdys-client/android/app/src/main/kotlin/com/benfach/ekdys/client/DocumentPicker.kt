package com.benfach.ekdys.client

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel.Result
import java.lang.ref.WeakReference

internal class PluginSelectionRequest private constructor(val id: Long, val timeoutMs: Long) {
    companion object {
        fun positiveInteger(value: Any?): Long? = when (value) {
            is Int -> value.toLong()
            is Long -> value
            else -> null
        }?.takeIf { it > 0 }

        fun parse(arguments: Any?): PluginSelectionRequest? {
            val fields = arguments as? Map<*, *> ?: return null
            if (fields.size != 2) return null
            val id = positiveInteger(fields["selection"]) ?: return null
            val timeout = positiveInteger(fields["timeoutMs"]) ?: return null
            return PluginSelectionRequest(id, timeout)
        }
    }
}

/** The UI thread owns the picker. Each background read borrows one selection. */
internal class DocumentPicker(private val activity: Activity, private val sources: AttachmentSources) {
    private enum class Document(val mime: String, val limit: Int = 0) {
        PLUGIN_FILE("*/*"),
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
        val plugin: PluginSelectionRequest?,
    ) {
        var reader: DocumentReader? = null
    }

    private val plugins = PluginInputs()
    private val main = Handler(Looper.getMainLooper())
    private var pending: Selection? = null
    private var dismissing = false

    // Only the current plugin read schedules a check. Progress extends the
    // deadline without touching the main-thread queue on every block or row.
    private val timeout = object : Runnable {
        override fun run() {
            val next = pending?.reader?.deadline?.nextCheck() ?: return
            if (next == 0L) cancel("package_unreadable") else main.postAtTime(this, next)
        }
    }

    fun handle(call: MethodCall, result: Result): Boolean {
        if (plugins.handle(call, result)) return true
        when (call.method) {
            "pluginDirectorySelection" -> result.success("folder")
            "selectLocalPlugin", "selectLocalPluginFolder" -> {
                val plugin = PluginSelectionRequest.parse(call.arguments)
                if (plugin == null) result.error("document_picker_invalid", null, null)
                else if (call.method == "selectLocalPluginFolder") select(Document.PLUGIN_FOLDER, result, plugin = plugin)
                else select(Document.PLUGIN_FILE, result, types = arrayOf(
                    "application/gzip", "application/x-gzip", "application/json", "application/octet-stream",
                ), plugin = plugin)
            }
            "cancelLocalPluginSelection" -> {
                val id = PluginSelectionRequest.positiveInteger(call.arguments)
                if (id == null) result.error("document_picker_invalid", null, null)
                else {
                    if (pending?.plugin?.id == id) cancel()
                    result.success(null)
                }
            }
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
        plugin: PluginSelectionRequest? = null,
    ) {
        if (pending != null || dismissing) return result.error("document_picker_busy", null, null)
        pending = Selection(document, result, maxCount, manifest, plugin)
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
        dismissing = false
        val selection = pending ?: return true
        if (selection.reader != null) return true
        val uri = data?.data
        when {
            code != Activity.RESULT_OK -> {
                pending = null
                selection.result.success(null)
            }
            selection.document == Document.ATTACHMENT -> attachments(selection, data)
            uri?.scheme != "content" -> {
                pending = null
                selection.result.success(null)
            }
            selection.plugin != null -> plugin(selection, uri)
            else -> read(selection, uri)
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
        val registry = sources
        load(selection, { reader -> uris.map { registry.describe(it, reader.signal) } }) { current, files ->
            val result = current.result
            if (files.any { it == null }) result.error("local_attachment_invalid", null, null)
            else result.success(uris.mapIndexed { index, uri -> sources.register(uri, files[index]!!) })
        }
    }

    private fun plugin(selection: Selection, uri: Uri) {
        val folder = selection.document == Document.PLUGIN_FOLDER
        val manifest = selection.manifest
        load(selection, { reader ->
            val metadata = if (folder) null else reader.describe(uri, includeSize = true)
            val name = if (folder) "plugin.json" else metadata?.name
            val files = when {
                folder -> reader.pluginFolder(uri, manifest)
                metadata?.isArchive == true -> reader.pluginArchive(uri, metadata)
                else -> null
            }
            name to files
        }) { current, (name, files) ->
            val result = current.result
            when {
                !folder && name == "plugin.json" ->
                    select(Document.PLUGIN_FOLDER, result, manifest = uri, plugin = current.plugin)
                files != null -> plugins.deliver(files) { fields ->
                    result.success(mapOf("name" to name, "files" to fields))
                }
                else -> result.error("package_unreadable", null, null)
            }
        }
    }

    private fun read(selection: Selection, uri: Uri) {
        val document = selection.document
        load(selection, { reader ->
            val bytes = reader.read(uri, document.limit)
            val name = if (document == Document.REVIEW) reader.describe(uri)?.name else null
            name to bytes
        }) { current, (name, bytes) ->
            val result = current.result
            when {
                document == Document.REVIEW && bytes == null -> result.error("document_unavailable", null, null)
                document == Document.REVIEW -> result.success(mapOf("name" to name, "data" to bytes))
                bytes != null -> result.success(bytes)
                document == Document.LOCAL_IMAGE -> result.error("local_image_invalid", null, null)
                else -> result.error("server_profile_invalid", null, null)
            }
        }
    }

    // A blocked provider must not keep an Activity or Flutter reply alive.
    private fun <T> load(
        selection: Selection,
        read: (DocumentReader) -> T,
        deliver: DocumentPicker.(Selection, T) -> Unit,
    ) {
        val deadline = selection.plugin?.let { DocumentDeadline(it.timeoutMs) }
        val reader = DocumentReader(activity.applicationContext.contentResolver, deadline)
        selection.reader = reader
        if (deadline != null) timeout.run()
        val owner = WeakReference(this)
        val ui = main
        Thread {
            val value = read(reader)
            val inTime = deadline?.finish() != false
            val posted = ui.post {
                try {
                    val picker = owner.get() ?: return@post
                    val current = picker.pending?.takeIf { it.reader === reader } ?: return@post
                    picker.pending = null
                    if (deadline != null) ui.removeCallbacks(picker.timeout)
                    if (inTime) picker.deliver(current, value)
                    else current.result.error("package_unreadable", null, null)
                } finally {
                    reader.clear()
                }
            }
            if (!posted) reader.clear()
        }.start()
    }

    private fun cancel(error: String = "document_picker_cancelled") {
        val selection = pending ?: return
        pending = null
        val reader = selection.reader
        if (reader == null) {
            // The shared activity request code cannot be reused until Android
            // returns the dismissed picker, even after its Flutter reply is gone.
            dismissing = true
            try {
                activity.finishActivity(ActivityRequest.SELECT_DOCUMENT.code)
            } catch (_: RuntimeException) {
                // The system may reject dismissal. Its eventual result still belongs to this request.
            }
        } else {
            if (reader.deadline != null) main.removeCallbacks(timeout)
            reader.cancel()
        }
        selection.result.error(error, null, null)
    }

    fun close() {
        plugins.close()
        cancel()
    }
}
