package com.benfach.ekdys.client

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.view.WindowManager
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.EventChannel
import java.io.File

class MainActivity : FlutterActivity() {
    private val attachmentSources by lazy { AttachmentSources(applicationContext.contentResolver) }
    private val attachmentClipboard by lazy { AttachmentClipboard(this, attachmentSources) }
    private val documents by lazy { DocumentPicker(this, attachmentSources) }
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

    private var pluginRuntime: PluginRuntime? = null
    private var account: AccountLogin? = null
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
                if (attachmentSources.handle(call, result)) return@setMethodCallHandler
                if (attachmentClipboard.handle(call, result)) return@setMethodCallHandler
                if (documents.handle(call, result)) return@setMethodCallHandler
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
                    "installUpdate", "saveUpdate" -> updateInstaller.start(call, result)
                    else -> result.notImplemented()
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

    @Deprecated("Activity results are owned by native system prompts")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (updateInstaller.selected(requestCode, resultCode, data)) return
        if (attachmentExport.selected(requestCode, resultCode, data)) return
        if (documents.selected(requestCode, resultCode, data)) return
        super.onActivityResult(requestCode, resultCode, data)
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
            updateInstaller.focusRestored()
            devices?.focusRestored()
            if (!checkedStartupNotification) {
                checkedStartupNotification = true
                notificationPermission(true)
            }
        } else {
            attachmentClipboard.cancel()
        }
    }

    override fun onStop() {
        attachmentClipboard.cancel()
        devices?.cancel()
        super.onStop()
    }

    override fun onDestroy() {
        attachmentClipboard.close()
        documents.close()
        attachmentSources.close()
        attachmentExport.close()
        updateInstaller.close()
        devices?.cancel()
        pluginRuntime?.close()
        account?.dispose()
        account = null
        keyboardPresence?.dispose()
        keyboardPresence = null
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
