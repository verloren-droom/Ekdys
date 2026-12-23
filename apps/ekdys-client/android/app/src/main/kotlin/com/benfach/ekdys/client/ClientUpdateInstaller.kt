package com.benfach.ekdys.client

import android.app.Activity
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.CancellationSignal
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.provider.Settings
import androidx.core.content.FileProvider
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.lang.ref.WeakReference

class ClientUpdateFileProvider : FileProvider()

internal class ClientUpdateInstaller(private val activity: MainActivity) {
    private class Pending(
        val source: ClientUpdatePackage,
        val saving: Boolean,
        val result: MethodChannel.Result,
        val signal: CancellationSignal = CancellationSignal(),
        var waitingFor: ActivityRequest? = null,
        var awaitingFocus: Boolean = false,
    )

    private var pending: Pending? = null
    private val cache get() = File(activity.cacheDir, "ekdys-updates")
    private val packages get() = activity.packageManager

    private fun candidate(path: String?): File? {
        return try {
            val root = cache.canonicalFile
            val file = path?.let { File(it) } ?: return null
            val directory = file.parentFile ?: return null
            file.takeIf {
                root == cache.absoluteFile && directory.parentFile == root &&
                    directoryName.matches(directory.name) && apkName.matches(file.name) &&
                    file == file.canonicalFile && file.isFile && file.length() in 1..maxBytes
            }
        } catch (_: Exception) {
            null
        }
    }

    fun start(call: MethodCall, result: MethodChannel.Result) {
        val saving = call.method == "saveUpdate"
        if (pending != null) {
            result.error(if (saving) "update_save_busy" else "update_install_busy", null, null)
            return
        }
        val file = candidate(call.argument("path"))
        val bytes = call.argument<Number>("bytes")?.toLong()
        val digest = call.argument<String>("sha256")
        if (file == null || bytes == null || file.length() != bytes || digest == null || !sha256.matches(digest)) {
            result.error("update_integrity", null, null)
            return
        }
        if (!saving && !activity.hasWindowFocus()) return result.success("deferred")
        val job = Pending(ClientUpdatePackage(file, bytes, digest), saving, result)
        pending = job
        try {
            if (saving) {
                val intent = Intent(Intent.ACTION_CREATE_DOCUMENT)
                    .addCategory(Intent.CATEGORY_OPENABLE)
                    .setType(mime)
                    .putExtra(Intent.EXTRA_TITLE, file.name)
                prompt(job, ActivityRequest.SAVE_UPDATE, intent)
            } else if (Build.VERSION.SDK_INT >= 26 && !packages.canRequestPackageInstalls()) {
                requireReplacement(file)
                val settings = Intent(
                    Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.fromParts("package", activity.packageName, null),
                )
                prompt(job, ActivityRequest.ALLOW_INSTALL, settings)
            } else {
                verify(job)
            }
        } catch (_: Exception) {
            fail(job, if (saving) "update_save_unavailable" else "update_install_unavailable")
        }
    }

    private fun prompt(job: Pending, request: ActivityRequest, intent: Intent) {
        job.waitingFor = request
        activity.startActivityForResult(intent, request.code)
    }

    @Suppress("DEPRECATION")
    private fun requireReplacement(file: File) {
        val archive = requireNotNull(packages.getPackageArchiveInfo(file.path, 0))
        val current = packages.getPackageInfo(activity.packageName, 0)
        val version = requireNotNull(apkName.matchEntire(file.name)).groupValues[1]
        require(archive.packageName == current.packageName && archive.versionName == version)
        require(if (Build.VERSION.SDK_INT >= 28) archive.longVersionCode >= current.longVersionCode
            else archive.versionCode >= current.versionCode)
    }

    @Suppress("DEPRECATION")
    private fun launch(job: Pending) {
        val file = candidate(job.source.file.path) ?: return fail(job, "update_integrity")
        requireReplacement(file)
        val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.updates", file)
        val intent = Intent(Intent.ACTION_INSTALL_PACKAGE)
            .setDataAndType(uri, mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            .putExtra(Intent.EXTRA_RETURN_RESULT, true)
        val handler = requireNotNull(packages.resolveActivity(
            intent, PackageManager.MATCH_DEFAULT_ONLY or PackageManager.MATCH_SYSTEM_ONLY,
        )?.activityInfo)
        intent.component = ComponentName(handler.packageName, handler.name)
        prompt(job, ActivityRequest.INSTALL_UPDATE, intent)
    }

    fun selected(request: Int, resultCode: Int, data: Intent?): Boolean {
        val job = pending ?: return false
        val expected = job.waitingFor ?: return false
        if (request != expected.code) return false
        job.waitingFor = null
        try {
            when (expected) {
                ActivityRequest.ALLOW_INSTALL -> {
                    when {
                        Build.VERSION.SDK_INT < 26 || !packages.canRequestPackageInstalls() ->
                            finish(job, "permission_required")
                        activity.hasWindowFocus() -> verify(job)
                        else -> job.awaitingFocus = true
                    }
                }
                ActivityRequest.INSTALL_UPDATE -> when (resultCode) {
                    Activity.RESULT_OK -> finish(job, "installed")
                    Activity.RESULT_CANCELED -> finish(job, "cancelled")
                    else -> fail(job, "update_install_failed")
                }
                ActivityRequest.SAVE_UPDATE -> {
                    val uri = data?.data
                    when {
                        resultCode == Activity.RESULT_CANCELED -> finish(job, false)
                        resultCode != Activity.RESULT_OK || uri?.scheme != "content" -> fail(job, "update_save_failed")
                        else -> verify(job, uri)
                    }
                }
                else -> return false
            }
        } catch (_: Exception) {
            fail(job, if (job.saving) "update_save_failed" else "update_install_unavailable")
        }
        return true
    }

    // Android can deliver the permission result before the window regains focus.
    fun focusRestored() {
        val job = pending ?: return
        if (!job.awaitingFocus) return
        job.awaitingFocus = false
        verify(job)
    }

    private fun verify(job: Pending, destination: Uri? = null) {
        val source = job.source
        if (candidate(source.file.path) == null) return fail(job, "update_integrity")
        val resolver = activity.applicationContext.contentResolver
        val signal = job.signal
        val owner = WeakReference(this)
        Thread {
            val error = try {
                val valid = if (destination == null) {
                    source.verify(signal::throwIfCanceled)
                } else {
                    source.verify(signal::throwIfCanceled) {
                        val target = requireNotNull(resolver.openFileDescriptor(destination, "wt", signal))
                        ParcelFileDescriptor.AutoCloseOutputStream(target)
                    }
                }
                if (valid) null else "update_integrity"
            } catch (_: Exception) {
                if (destination == null) "update_install_unavailable" else "update_save_failed"
            }
            Handler(Looper.getMainLooper()).post {
                owner.get()?.verified(signal, error)
            }
        }.start()
    }

    private fun verified(signal: CancellationSignal, error: String?) {
        val job = pending ?: return
        if (job.signal !== signal) return
        if (error != null) return fail(job, error)
        if (job.saving) return finish(job, true)
        if (!activity.hasWindowFocus()) return finish(job, "deferred")
        try {
            if (Build.VERSION.SDK_INT >= 26 && !packages.canRequestPackageInstalls()) {
                return finish(job, "permission_required")
            }
            launch(job)
        } catch (_: Exception) {
            fail(job, "update_install_unavailable")
        }
    }

    private fun finish(job: Pending, value: Any) {
        pending = null
        job.result.success(value)
    }

    private fun fail(job: Pending, error: String) {
        pending = null
        job.result.error(error, null, null)
    }

    fun close() {
        val job = pending ?: return
        job.signal.cancel()
        finish(job, if (job.saving) false else "cancelled")
    }

    fun cleanAbandonedDownloads() {
        if (cleanedOnStartup) return
        cleanedOnStartup = true
        val abandoned = try {
            if (cache.absoluteFile != cache.canonicalFile) return
            cache.listFiles()?.filter { directoryName.matches(it.name) }.orEmpty()
        } catch (_: Exception) {
            return
        }
        if (abandoned.isEmpty()) return
        Thread {
            for (directory in abandoned) {
                try {
                    if (directory != directory.canonicalFile) continue
                    for (file in directory.listFiles().orEmpty()) {
                        if (apkName.matches(file.name) && file == file.canonicalFile && file.isFile) file.delete()
                    }
                    directory.delete()
                } catch (_: Exception) {
                    // This is an app cache. A failed cleanup leaves the candidate isolated.
                }
            }
        }.start()
    }

    companion object {
        private const val mime = "application/vnd.android.package-archive"
        private val sha256 = Regex("[a-f0-9]{64}")
        private const val maxBytes = 128L * 1024 * 1024
        private val directoryName = Regex("ekdys-update-[a-zA-Z0-9]+")
        private val apkName = Regex("""ekdys-(\d{1,5}\.\d{1,5}\.\d{1,5})(?:-preview\.[1-9]\d{0,9})?-android-arm64\.apk""")
        private var cleanedOnStartup = false
    }
}
