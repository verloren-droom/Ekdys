package com.benfach.ekdys.client

import android.app.Activity
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import io.flutter.plugin.common.MethodChannel
import java.io.File

class ClientUpdateFileProvider : FileProvider()

internal class ClientUpdateInstaller(private val activity: MainActivity) {
    private data class Install(val file: File, val result: MethodChannel.Result)
    private var pending: Install? = null
    val busy: Boolean get() = pending != null

    private val cache get() = File(activity.cacheDir, "ekdys-updates")
    private val packages get() = activity.packageManager

    fun candidate(path: String?): File? {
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

    @Suppress("DEPRECATION")
    fun install(path: String?, result: MethodChannel.Result) {
        val file = candidate(path)
        if (busy || file == null) {
            result.error("update_install_input", null, null)
            return
        }
        if (!activity.hasWindowFocus()) {
            result.success("deferred")
            return
        }
        val install = Install(file, result)
        try {
            requireReplacement(file)
            if (Build.VERSION.SDK_INT >= 26 && !packages.canRequestPackageInstalls()) {
                pending = install
                val settings = Intent(
                    Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.fromParts("package", activity.packageName, null),
                )
                activity.startActivityForResult(settings, permissionRequest)
            } else {
                launch(install)
            }
        } catch (_: Exception) {
            pending = null
            result.error("update_install_unavailable", null, null)
        }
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
    private fun launch(install: Install) {
        val file = requireNotNull(candidate(install.file.path))
        val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.updates", file)
        val intent = Intent(Intent.ACTION_INSTALL_PACKAGE)
            .setDataAndType(uri, mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            .putExtra(Intent.EXTRA_RETURN_RESULT, true)
        val handler = requireNotNull(packages.resolveActivity(
            intent, PackageManager.MATCH_DEFAULT_ONLY or PackageManager.MATCH_SYSTEM_ONLY,
        )?.activityInfo)
        intent.component = ComponentName(handler.packageName, handler.name)
        pending = install
        activity.startActivityForResult(intent, installRequest)
    }

    fun selected(request: Int, resultCode: Int): Boolean {
        if (request != permissionRequest && request != installRequest) return false
        val install = pending ?: return true
        pending = null
        if (request == permissionRequest) {
            try {
                if (Build.VERSION.SDK_INT >= 26 && packages.canRequestPackageInstalls()) launch(install)
                else install.result.success("permission_required")
            } catch (_: Exception) {
                pending = null
                install.result.error("update_install_unavailable", null, null)
            }
        } else {
            when (resultCode) {
                Activity.RESULT_OK -> install.result.success("installed")
                Activity.RESULT_CANCELED -> install.result.success("cancelled")
                else -> install.result.error("update_install_failed", null, null)
            }
        }
        return true
    }

    fun close() {
        pending?.result?.success("cancelled")
        pending = null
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
        const val mime = "application/vnd.android.package-archive"
        private const val maxBytes = 128L * 1024 * 1024
        private const val installRequest = 5145
        private const val permissionRequest = 5146
        private val directoryName = Regex("ekdys-update-[a-zA-Z0-9]+")
        private val apkName = Regex("""ekdys-(\d{1,5}\.\d{1,5}\.\d{1,5})(?:-preview\.[1-9]\d{0,9})?-android-arm64\.apk""")
        private var cleanedOnStartup = false
    }
}
