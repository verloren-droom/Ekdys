package com.benfach.ekdys.client

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PersistableBundle
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.view.WindowManager
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.EventChannel
import java.io.ByteArrayOutputStream
import java.io.File
import org.json.JSONObject

class MainActivity : FlutterActivity() {
    private val attachmentExport = AttachmentExport(this)
    private val updateInstaller = ClientUpdateInstaller(this)
    private var devices: DeviceAccess? = null
    private var pendingNotificationPermission: MethodChannel.Result? = null
    internal var requestingNotificationPermission = false
        private set
    private val notificationSettings by lazy { getSharedPreferences("app-notifications", MODE_PRIVATE) }
    private var checkedStartupNotification = false

    private enum class NotificationKind(val id: Int, val channel: String) {
        ANNOUNCEMENT(1, "server-announcements"),
        PLUGIN(2, "plugin-notifications"),
        REGISTRATION(3, "registration-applications"),
        AVATAR_REVIEW(4, "avatar-review");

        companion object {
            fun clientKind(value: Any?): NotificationKind? = when (value) {
                "announcement" -> ANNOUNCEMENT
                "registration" -> REGISTRATION
                "avatarReview" -> AVATAR_REVIEW
                else -> null
            }
        }
    }

    private var pendingSave: Pair<File, MethodChannel.Result>? = null
    private enum class Document(val mime: String, val limit: Int) {
        PLUGIN_FILE("*/*", 10 * 1024 * 1024),
        SERVER_PROFILE("application/json", 128 * 1024),
        LOCAL_IMAGE("image/*", 2 * 1024 * 1024),
        ATTACHMENT_FILE("*/*", LocalMediaPlayback.maximumBytes),
        PLUGIN_FOLDER("*/*", 0),
        REVIEW("*/*", reviewedDocumentLimit),
    }

    private data class DocumentSelection(
        val document: Document,
        val result: MethodChannel.Result,
        val maxCount: Int,
        val maxBytes: Int,
        val selectedManifest: Uri?,
    )
    private var pendingDocument: DocumentSelection? = null
    private var pendingAttachmentPaste: MethodChannel.Result? = null
    private var pluginRuntime: PluginRuntime? = null
    private var account: AccountLogin? = null
    private var copying = false
    private var keyboardPresence: KeyboardPresence? = null

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        updateInstaller.cleanAbandonedDownloads()
        flutterEngine.platformViewsController.registry
            .registerViewFactory("app.ekdys/media", LocalMediaPlayback(flutterEngine.dartExecutor.binaryMessenger))
        devices = DeviceAccess(this, MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "app.ekdys/device"))
        pluginRuntime = PluginRuntime(this, MethodChannel(flutterEngine.dartExecutor.binaryMessenger,
            "app.ekdys/plugin-runtime"), ::cliExecutable)
        account = AccountLogin(
            this, MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "app.ekdys/account"),
            ::cliExecutable,
        )
        keyboardPresence = KeyboardPresence(this).also {
            EventChannel(flutterEngine.dartExecutor.binaryMessenger, "app.ekdys/keyboard")
                .setStreamHandler(it)
        }
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "app.ekdys/client")
            .setMethodCallHandler { call, result ->
                if (attachmentExport.handle(call, result)) return@setMethodCallHandler
                when (call.method) {
                    "notificationPermission" -> {
                        val request = call.arguments as? Boolean
                        if (request == null) result.success(false)
                        else notificationPermission(request, result)
                        return@setMethodCallHandler
                    }
                    "canPostClientNotification" -> {
                        val kind = NotificationKind.clientKind(call.arguments)
                        result.success(kind != null && canPostNotification(kind))
                        return@setMethodCallHandler
                    }
                    "showClientNotification" -> {
                        val values = call.arguments as? List<*>
                        val kind = NotificationKind.clientKind(values?.firstOrNull())
                        val title = values?.getOrNull(1) as? String
                        val text = values?.getOrNull(2) as? String
                        result.success(values?.size == 3 && kind != null && title != null && text != null &&
                            showNotification(kind, title, text))
                        return@setMethodCallHandler
                    }
                    "clearClientNotification" -> {
                        NotificationKind.clientKind(call.arguments)?.let { notificationManager.cancel(it.id) }
                        result.success(null)
                        return@setMethodCallHandler
                    }
                    "screenPrivacyCoverage" -> {
                        result.success("window")
                        return@setMethodCallHandler
                    }
                    "setScreenPrivacy" -> {
                        val enabled = call.arguments as? Boolean
                        if (enabled == null) {
                            result.error("screen_privacy_invalid", null, null)
                        } else {
                            val flag = WindowManager.LayoutParams.FLAG_SECURE
                            if (enabled) window.addFlags(flag) else window.clearFlags(flag)
                            account?.screenPrivacyEnabled = enabled
                            result.success(null)
                        }
                        return@setMethodCallHandler
                    }
                    "pluginDirectorySelection" -> {
                        result.success("folder")
                        return@setMethodCallHandler
                    }
                    "selectLocalPlugin", "selectLocalPluginFolder" -> {
                        selectDocument(if (call.method == "selectLocalPlugin") Document.PLUGIN_FILE else Document.PLUGIN_FOLDER, result)
                        return@setMethodCallHandler
                    }
                    "reviewedDocumentMode" -> return@setMethodCallHandler result.success("copy")
                    "chooseReviewedDocument" -> return@setMethodCallHandler selectDocument(Document.REVIEW, result)
                    "selectServerProfile" -> {
                        selectDocument(Document.SERVER_PROFILE, result)
                        return@setMethodCallHandler
                    }
                    "selectAttachmentFiles" -> {
                        val args = call.arguments as? Map<*, *>
                        val mimeTypes = args?.get("types") as? List<*>
                        val types = mimeTypes?.filterIsInstance<String>()
                        val maxCount = args?.get("maxCount") as? Int
                        val maxBytes = args?.get("maxBytes") as? Int
                        if (args?.size == 3 && !types.isNullOrEmpty() &&
                            types.size == mimeTypes.size && types.distinct().size == types.size &&
                            types.all { it in attachmentTypes || it == "image/png" || it == "image/jpeg" } &&
                            maxCount != null && maxCount in 1..4 && maxBytes != null &&
                            maxBytes in 1..Document.ATTACHMENT_FILE.limit) {
                            selectDocument(Document.ATTACHMENT_FILE, result, fileTypes = types.toTypedArray(),
                                maxCount = maxCount, maxBytes = maxBytes)
                        } else result.error("local_attachment_invalid", null, null)
                        return@setMethodCallHandler
                    }
                    "attachmentClipboardLimit" -> {
                        result.success(clipboardAttachmentLimit)
                        return@setMethodCallHandler
                    }
                    "pasteLocalAttachment" -> {
                        if (call.arguments == null) pasteAttachment(result)
                        else result.error("local_attachment_invalid", null, null)
                        return@setMethodCallHandler
                    }
                    "copyLocalAttachment" -> {
                        result.success(copyAttachment(call.arguments))
                        return@setMethodCallHandler
                    }
                    "selectLocalImage" -> {
                        val animation = call.arguments as? Boolean
                        if (animation == null) {
                            result.error("document_picker_invalid", null, null)
                        } else {
                            selectDocument(Document.LOCAL_IMAGE, result, animation)
                        }
                        return@setMethodCallHandler
                    }
                    "installUpdate" -> {
                        if (pendingSave != null || copying) result.error("update_install_busy", null, null)
                        else updateInstaller.install(call.argument("path"), result)
                        return@setMethodCallHandler
                    }
                }
                if (call.method != "saveUpdate") {
                    result.notImplemented()
                    return@setMethodCallHandler
                }
                if (pendingSave != null || copying || updateInstaller.busy) {
                    result.error("update_save_busy", null, null)
                    return@setMethodCallHandler
                }
                val file = updateInstaller.candidate(call.argument("path"))
                if (file == null) {
                    result.error("update_save_input", null, null)
                    return@setMethodCallHandler
                }
                pendingSave = Pair(file, result)
                try {
                    val intent = Intent(Intent.ACTION_CREATE_DOCUMENT)
                        .addCategory(Intent.CATEGORY_OPENABLE)
                        .setType(ClientUpdateInstaller.mime)
                        .putExtra(Intent.EXTRA_TITLE, file.name)
                    startActivityForResult(intent, ActivityRequest.SAVE_UPDATE.code)
                } catch (_: Exception) {
                    pendingSave = null
                    result.error("update_save_unavailable", null, null)
                }
            }
    }

    private val notificationManager: NotificationManager
        get() = getSystemService(NotificationManager::class.java)

    private fun canPostNotification(kind: NotificationKind): Boolean = notificationManager.areNotificationsEnabled() &&
        (Build.VERSION.SDK_INT < 26 ||
            notificationManager.getNotificationChannel(kind.channel)?.importance != NotificationManager.IMPORTANCE_NONE)

    internal fun canPostPluginNotification(): Boolean = canPostNotification(NotificationKind.PLUGIN)

    private fun notificationPermission(request: Boolean, result: MethodChannel.Result? = null) {
        if (request && Build.VERSION.SDK_INT >= 33 &&
            !notificationSettings.getBoolean("permissionAsked", false) &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            if (requestingNotificationPermission || devices?.requestingPermission == true || !hasWindowFocus()) {
                result?.success(false)
                return
            }
            pendingNotificationPermission = result
            requestingNotificationPermission = true
            try {
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQUEST_NOTIFICATION_PERMISSION)
                notificationSettings.edit().putBoolean("permissionAsked", true).apply()
            } catch (_: RuntimeException) {
                requestingNotificationPermission = false
                pendingNotificationPermission = null
                result?.success(false)
            }
        } else {
            result?.success(notificationManager.areNotificationsEnabled())
        }
    }

    internal fun showPluginNotification(title: String, text: String): Boolean =
        showNotification(NotificationKind.PLUGIN, title, text)

    private fun showNotification(kind: NotificationKind, title: String, text: String): Boolean {
        if (title.isEmpty() || title.toByteArray().size > 512 ||
            text.isEmpty() || text.toByteArray().size > 512 ||
            !canPostNotification(kind)) return false
        val launch = Intent(this, MainActivity::class.java).addFlags(
            Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP,
        )
        val open = PendingIntent.getActivity(this, kind.id, launch, PendingIntent.FLAG_IMMUTABLE)
        return try {
            @Suppress("DEPRECATION")
            val builder = if (Build.VERSION.SDK_INT >= 26) {
                notificationManager.createNotificationChannel(
                    NotificationChannel(kind.channel, title, NotificationManager.IMPORTANCE_DEFAULT),
                )
                Notification.Builder(this, kind.channel)
            } else Notification.Builder(this)
            notificationManager.notify(kind.id, builder
                .setSmallIcon(R.drawable.logo)
                .setContentTitle(title)
                .setContentText(text)
                .setContentIntent(open)
                .setAutoCancel(true)
                .build())
            true
        } catch (_: SecurityException) {
            false
        }
    }

    private fun cliExecutable(): String? {
        val directory = File(applicationInfo.nativeLibraryDir)
        val cli = File(directory, "libekdys_cli.so")
        val worker = File(directory, "libekdys_worker.so")
        return cli.path.takeIf { cli.canExecute() && worker.canExecute() }
    }

    // ClipData is sent through Binder and has a separate transaction budget.
    private val clipboardAttachmentLimit = 128 * 1024
    private val clipboardAttachmentType = "application/vnd.ekdys.attachment"

    private fun copyAttachment(arguments: Any?): Boolean {
        if (!hasWindowFocus()) return false
        val data = arguments as? Map<*, *> ?: return false
        if (data.keys != setOf("bytes", "name")) return false
        val bytes = data["bytes"] as? ByteArray ?: return false
        val name = data["name"]?.let { it as? String ?: return false }
        if (bytes.size !in 1..clipboardAttachmentLimit ||
            (name != null && name.toByteArray().size !in 1..64)) return false
        val clipboard = getSystemService(ClipboardManager::class.java) ?: return false
        val description = ClipDescription("Ekdys", arrayOf(clipboardAttachmentType)).apply {
            extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
        }
        val item = Intent(clipboardAttachmentType).putExtra("bytes", bytes).putExtra("name", name)
        return try {
            clipboard.setPrimaryClip(ClipData(description, ClipData.Item(item)))
            true
        } catch (_: RuntimeException) {
            false
        } finally {
            bytes.fill(0)
        }
    }

    private fun pasteAttachment(result: MethodChannel.Result) {
        if (!hasWindowFocus() || pendingAttachmentPaste != null) {
            result.success(null)
            return
        }
        val clipboard = getSystemService(ClipboardManager::class.java)
        val clip = try { clipboard?.primaryClip } catch (_: SecurityException) { null }
        if (clip?.itemCount == 1 && clip.description.hasMimeType(clipboardAttachmentType)) {
            val data = try {
                clip.getItemAt(0).intent?.takeIf { it.action == clipboardAttachmentType }?.let {
                    val bytes = it.getByteArrayExtra("bytes")
                    val name = it.getStringExtra("name")
                    if (bytes == null || bytes.size !in 1..clipboardAttachmentLimit ||
                        (name != null && name.toByteArray().size !in 1..64)) null
                    else if (name == null) mapOf("bytes" to bytes)
                    else mapOf("bytes" to bytes, "name" to name)
                }
            } catch (_: RuntimeException) {
                null
            }
            if (data == null) result.error("local_attachment_invalid", null, null)
            else result.success(data)
            return
        }
        val uri = if (clip?.itemCount == 1) clip.getItemAt(0).uri else null
        if (uri?.scheme != "content") {
            result.success(null)
            return
        }
        pendingAttachmentPaste = result
        Thread {
            val type = try { contentResolver.getType(uri) } catch (_: Exception) { null }
            val image = type == "image/png" || type == "image/jpeg"
            val file = attachmentTypes.contains(type)
            val name = if (image || file) displayName(uri) else null
            val bytes = when {
                image -> readDocumentBytes(uri, Document.LOCAL_IMAGE.limit)
                name != null -> readDocumentBytes(uri, Document.ATTACHMENT_FILE.limit)
                else -> null
            }
            runOnUiThread {
                if (pendingAttachmentPaste === result) {
                    pendingAttachmentPaste = null
                    if (!hasWindowFocus() || (!image && !file)) result.success(null)
                    else if (bytes == null) result.error("local_attachment_invalid", null, null)
                    else if (name == null) result.success(mapOf("bytes" to bytes))
                    else result.success(mapOf("bytes" to bytes, "name" to name))
                }
            }
        }.start()
    }

    private val attachmentTypes = arrayOf("text/plain", "text/csv", "application/json", "application/pdf", "audio/mp4", "video/mp4")

    private fun displayName(uri: Uri): String? = try {
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0)?.takeIf { name -> name.length in 1..64 } else null
        }
    } catch (_: Exception) {
        null
    }

    private fun readDocumentBytes(uri: Uri, limit: Int): ByteArray? {
        return try {
            contentResolver.openAssetFileDescriptor(uri, "r")?.use { file ->
                val length = file.length
                if (length < 0) {
                    return@use file.createInputStream().use { input ->
                        val output = ByteArrayOutputStream()
                        val buffer = ByteArray(8192)
                        while (true) {
                            val count = input.read(buffer)
                            if (count == -1) break
                            require(count > 0 && count <= limit - output.size())
                            output.write(buffer, 0, count)
                        }
                        require(output.size() > 0)
                        output.toByteArray()
                    }
                }
                require(length in 1..limit.toLong())
                file.createInputStream().use { input ->
                    val output = ByteArray(length.toInt())
                    var offset = 0
                    while (offset < output.size) {
                        val count = input.read(output, offset, output.size - offset)
                        require(count > 0)
                        offset += count
                    }
                    require(input.read() == -1)
                    output
                }
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun selectDocument(
        document: Document,
        result: MethodChannel.Result,
        allowAnimation: Boolean = false,
        fileTypes: Array<String> = emptyArray(),
        maxCount: Int = 1,
        maxBytes: Int = document.limit,
        selectedManifest: Uri? = null,
    ) {
        if (pendingDocument != null) {
            result.error("document_picker_busy", null, null)
            return
        }
        pendingDocument = DocumentSelection(document, result, maxCount, maxBytes, selectedManifest)
        try {
            val intent = if (document == Document.PLUGIN_FOLDER) {
                Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).also {
                    if (selectedManifest != null && Build.VERSION.SDK_INT >= 26) {
                        it.putExtra(DocumentsContract.EXTRA_INITIAL_URI, selectedManifest)
                    }
                }
            } else Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(document.mime)
            if (document == Document.PLUGIN_FILE) {
                intent.putExtra(Intent.EXTRA_MIME_TYPES,
                    arrayOf("application/gzip", "application/x-gzip", "application/json", "application/octet-stream"))
            }
            if (document == Document.LOCAL_IMAGE) {
                val types = if (allowAnimation) arrayOf("image/png", "image/jpeg", "image/gif")
                    else arrayOf("image/png", "image/jpeg")
                intent.putExtra(Intent.EXTRA_MIME_TYPES, types)
            }
            if (document == Document.ATTACHMENT_FILE) {
                intent.putExtra(Intent.EXTRA_MIME_TYPES, fileTypes)
                intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, maxCount > 1)
            }
            startActivityForResult(intent, ActivityRequest.SELECT_DOCUMENT.code)
        } catch (_: Exception) {
            pendingDocument = null
            result.error("document_picker_unavailable", null, null)
        }
    }

    @Deprecated("Activity results are owned by native system prompts")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (updateInstaller.selected(requestCode, resultCode)) return
        if (attachmentExport.selected(requestCode, resultCode, data)) return
        if (requestCode == ActivityRequest.SELECT_DOCUMENT.code) {
            val selection = pendingDocument ?: return
            val (document, pending) = selection
            if (resultCode != Activity.RESULT_OK) {
                pendingDocument = null
                pending.success(null)
                return
            }
            if (document == Document.ATTACHMENT_FILE) {
                val clip = data?.clipData
                if (clip != null && clip.itemCount > selection.maxCount) {
                    pendingDocument = null
                    pending.error("attachment_count_exceeded", null, null)
                    return
                }
                val uris = if (clip == null) listOfNotNull(data?.data)
                    else (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
                if (uris.isEmpty() || (clip != null && uris.size != clip.itemCount) ||
                    uris.any { it.scheme != "content" } || uris.distinct().size != uris.size) {
                    pendingDocument = null
                    pending.error("local_attachment_invalid", null, null)
                    return
                }
                Thread {
                    val files = mutableListOf<Map<String, Any>>()
                    fun clear() { files.forEach { (it["bytes"] as? ByteArray)?.fill(0) } }
                    for (uri in uris) {
                        val name = displayName(uri) ?: break
                        val image = name.substringAfterLast('.').lowercase(java.util.Locale.ROOT) in
                            listOf("png", "jpg", "jpeg")
                        val bytes = readDocumentBytes(uri,
                            if (image) minOf(Document.LOCAL_IMAGE.limit, selection.maxBytes) else selection.maxBytes)
                        if (bytes != null) {
                            files.add(mapOf("bytes" to bytes, "name" to name))
                        } else {
                            val size = try {
                                contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use {
                                    if (it.moveToFirst() && !it.isNull(0)) it.getLong(0).takeIf { value -> value >= 0 }
                                    else null
                                }
                            } catch (_: Exception) {
                                null
                            } ?: break
                            files.add(mapOf("size" to size, "name" to name))
                        }
                    }
                    runOnUiThread {
                        if (pendingDocument !== selection) clear()
                        else {
                            pendingDocument = null
                            try {
                                if (files.size == uris.size) pending.success(files)
                                else pending.error("local_attachment_invalid", null, null)
                            } finally {
                                clear()
                            }
                        }
                    }
                }.start()
                return
            }
            val uri = data?.data
            if (uri?.scheme != "content") {
                pendingDocument = null
                pending.success(null)
                return
            }
            Thread {
                if (document == Document.PLUGIN_FILE || document == Document.PLUGIN_FOLDER) {
                    val name = if (document == Document.PLUGIN_FILE) displayName(uri) else "plugin.json"
                    val files = when {
                        document == Document.PLUGIN_FOLDER -> readPluginFolder(uri, selection.selectedManifest)
                        name?.endsWith(".tar.gz", ignoreCase = true) == true ||
                            name?.endsWith(".tgz", ignoreCase = true) == true ->
                            readDocumentBytes(uri, document.limit)?.let { mapOf("archive" to it) }
                        else -> null
                    }
                    runOnUiThread {
                        if (pendingDocument === selection) {
                            pendingDocument = null
                            when {
                                document == Document.PLUGIN_FILE && name == "plugin.json" ->
                                    selectDocument(Document.PLUGIN_FOLDER, pending, selectedManifest = uri)
                                files != null -> pending.success(mapOf("name" to name, "files" to files))
                                else -> pending.error("package_unreadable", null, null)
                            }
                        }
                    }
                    return@Thread
                }
                val bytes = readDocumentBytes(uri, document.limit)
                val name = if (document == Document.REVIEW) displayName(uri) else null
                runOnUiThread {
                    if (pendingDocument === selection) {
                        pendingDocument = null
                        when {
                            document == Document.REVIEW -> {
                                try {
                                    if (bytes == null) pending.error("document_unavailable", null, null)
                                    else pending.success(mapOf("name" to name, "data" to bytes))
                                } finally {
                                    bytes?.fill(0)
                                }
                            }
                            bytes != null -> pending.success(bytes)
                            document == Document.LOCAL_IMAGE ->
                                pending.error("local_image_invalid", null, null)
                            else -> pending.error("server_profile_invalid", null, null)
                        }
                    } else bytes?.fill(0)
                }
            }.start()
            return
        }
        if (requestCode != ActivityRequest.SAVE_UPDATE.code) {
            super.onActivityResult(requestCode, resultCode, data)
            return
        }
        val pending = pendingSave ?: return
        pendingSave = null
        val uri = data?.data
        if (resultCode != Activity.RESULT_OK || uri == null) {
            pending.second.success(null)
            return
        }
        copying = true
        Thread {
            val saved = try {
                pending.first.inputStream().use { input ->
                    contentResolver.openOutputStream(uri, "w")?.use { output ->
                        input.copyTo(output, 64 * 1024)
                        output.flush()
                    } ?: error("output unavailable")
                }
                true
            } catch (_: Exception) {
                false
            }
            runOnUiThread {
                copying = false
                if (saved) pending.second.success(uri.toString())
                else pending.second.error("update_save_failed", null, null)
            }
        }.start()
    }

    private fun readPluginFolder(uri: Uri, selectedManifest: Uri?): Map<String, ByteArray>? {
        return try {
            val document = DocumentsContract.getTreeDocumentId(uri)
            val children = DocumentsContract.buildChildDocumentsUriUsingTree(uri, document)
            val names = arrayOf("plugin.json", "plugin.js", "plugin.lua", "resources.bin")
            val files = mutableMapOf<String, Uri>()
            val columns = arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_DOCUMENT_ID, DocumentsContract.Document.COLUMN_MIME_TYPE)
            contentResolver.query(children, columns, null, null, null)?.use { rows ->
                while (rows.moveToNext()) {
                    val name = rows.getString(0)
                    if (name !in names) continue
                    if (rows.getString(2) == DocumentsContract.Document.MIME_TYPE_DIR || files.containsKey(name)) return null
                    files[name] = DocumentsContract.buildDocumentUriUsingTree(uri, rows.getString(1))
                }
            } ?: return null
            val manifestUri = files["plugin.json"] ?: return null
            if (selectedManifest != null &&
                (manifestUri.authority != selectedManifest.authority ||
                    DocumentsContract.getDocumentId(manifestUri) != DocumentsContract.getDocumentId(selectedManifest))) {
                return null
            }
            val manifest = readDocumentBytes(manifestUri, 16 * 1024) ?: return null
            val entry = JSONObject(manifest.decodeToString(throwOnInvalidSequence = true)).optString("entry")
            if (entry != "plugin.js" && entry != "plugin.lua") return null
            val source = files[entry]?.let { readDocumentBytes(it, 1024 * 1024) } ?: return null
            buildMap {
                put("manifest", manifest)
                put("source", source)
                files["resources.bin"]?.let { put("resources", readDocumentBytes(it, 8 * 1024 * 1024) ?: return null) }
            }
        } catch (_: Exception) {
            null
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, grantResults: IntArray) {
        if (requestCode == REQUEST_NOTIFICATION_PERMISSION) {
            requestingNotificationPermission = false
            pendingNotificationPermission?.success(notificationManager.areNotificationsEnabled())
            pendingNotificationPermission = null
        } else if (devices?.permissionResult(requestCode) != true) {
            super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            devices?.focusRestored()
            if (!checkedStartupNotification) {
                checkedStartupNotification = true
                notificationPermission(true)
            }
        }
    }

    override fun onStop() {
        devices?.cancel()
        super.onStop()
    }

    override fun onDestroy() {
        attachmentExport.close()
        updateInstaller.close()
        pendingAttachmentPaste?.success(null)
        pendingAttachmentPaste = null
        devices?.cancel()
        pluginRuntime?.close()
        account?.dispose()
        account = null
        keyboardPresence?.dispose()
        keyboardPresence = null
        pendingSave?.second?.error("update_save_cancelled", null, null)
        pendingSave = null
        pendingDocument?.result?.error("document_picker_cancelled", null, null)
        pendingDocument = null
        pendingNotificationPermission?.success(false)
        pendingNotificationPermission = null
        notificationManager.cancel(NotificationKind.ANNOUNCEMENT.id)
        notificationManager.cancel(NotificationKind.REGISTRATION.id)
        notificationManager.cancel(NotificationKind.AVATAR_REVIEW.id)
        super.onDestroy()
    }

    companion object {
        private const val REQUEST_NOTIFICATION_PERMISSION = 5143
    }
}
