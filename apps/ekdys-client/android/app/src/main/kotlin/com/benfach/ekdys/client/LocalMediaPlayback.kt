package com.benfach.ekdys.client

import android.content.Context
import android.media.AudioAttributes
import android.media.MediaDataSource
import android.media.MediaPlayer
import android.os.Handler
import android.os.Looper
import java.io.IOException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import android.view.Gravity
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.widget.FrameLayout
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.StandardMessageCodec
import io.flutter.plugin.platform.PlatformView
import io.flutter.plugin.platform.PlatformViewFactory
import kotlin.math.min
import kotlin.math.roundToInt

private fun mediaInteger(value: Any?): Long? = when (value) {
    is Int -> value.toLong()
    is Long -> value
    else -> null
}

internal class LocalMediaPlayback(private val messenger: BinaryMessenger) :
    PlatformViewFactory(StandardMessageCodec.INSTANCE) {
    override fun create(context: Context, viewId: Int, args: Any?): PlatformView {
        val params = args as? Map<*, *>
        val id = mediaInteger(params?.get("id")) ?: 0L
        val size = mediaInteger(params?.get("size")) ?: 0L
        val format = params?.get("format")
        val channel = MethodChannel(messenger, "app.ekdys/media/$viewId")
        if (id <= 0 || size <= 0 || (format != "video" && format != "audio")) {
            return object : PlatformView {
                private val empty = View(context)
                init {
                    channel.setMethodCallHandler { call, result ->
                        result.success(if (call.method == "dispose") null else mapOf("status" to "failed"))
                    }
                }
                override fun getView() = empty
                override fun dispose() { channel.setMethodCallHandler(null) }
            }
        }
        val source = MethodChannel(messenger, "app.ekdys/media/source")
        return PlaybackView(context, MediaBytes(source, id, size), format == "video", channel)
    }
}

private class MediaBytes(
    private val channel: MethodChannel,
    private val id: Long,
    private val length: Long,
) : MediaDataSource() {
    private val main = Handler(Looper.getMainLooper())
    @Volatile private var closed = false
    @Volatile private var pending: CompletableFuture<ByteArray?>? = null

    override fun getSize(): Long = if (closed) 0 else length

    // MediaPlayer reads on its decoder thread. Only the channel invocation
    // runs on the UI thread. Disposal wakes the reader before player.release().
    @Synchronized
    override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
        if (size == 0) return 0
        if (closed || position < 0 || position >= length || offset < 0 ||
            offset > buffer.size || size < 0 || size > buffer.size - offset) return -1
        if (Looper.myLooper() == Looper.getMainLooper()) throw IOException("media_thread")
        val read = CompletableFuture<ByteArray?>()
        val request = Runnable {
            if (read.isDone) return@Runnable
            try {
                channel.invokeMethod("read", listOf(id, position, size), object : MethodChannel.Result {
                    override fun success(result: Any?) {
                        val bytes = result as? ByteArray
                        if (!read.complete(bytes)) bytes?.fill(0)
                    }
                    override fun error(code: String, message: String?, details: Any?) { read.complete(null) }
                    override fun notImplemented() { read.complete(null) }
                })
            } catch (_: RuntimeException) {
                read.complete(null)
            }
        }
        pending = read
        try {
            if (closed) return -1
            if (!main.post(request)) throw IOException("media_unavailable")
            val bytes = read.get(5, TimeUnit.SECONDS)
            if (closed) return -1
            if (bytes == null) throw IOException("media_unavailable")
            if (bytes.isEmpty() || bytes.size > size || bytes.size > length - position) throw IOException("media_range")
            bytes.copyInto(buffer, offset)
            return bytes.size
        } catch (_: TimeoutException) {
            throw IOException("media_read_timeout")
        } catch (error: InterruptedException) {
            Thread.currentThread().interrupt()
            throw IOException("media_interrupted", error)
        } finally {
            // Exactly one owner wipes the bytes, even if the callback races a timeout.
            if (read.complete(null) || closed) main.removeCallbacks(request)
            read.getNow(null)?.fill(0)
            pending = null
        }
    }

    override fun close() {
        closed = true
        pending?.complete(null)
    }
}

private class PlaybackView(
    context: Context,
    private val source: MediaBytes,
    private val video: Boolean,
    private val channel: MethodChannel,
) : PlatformView {
    private val layout = FrameLayout(context)
    private val surface = if (video) SurfaceView(context) else null
    private var player: MediaPlayer? = null
    private var ready = false
    private var playing = false

    init {
        if (surface != null) {
            layout.addView(surface, FrameLayout.LayoutParams(-1, -1, Gravity.CENTER))
            layout.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> updatePlayer { fitVideo(it) } }
            surface.holder.addCallback(object : SurfaceHolder.Callback {
                override fun surfaceCreated(holder: SurfaceHolder) {
                    updatePlayer {
                        it.setDisplay(holder)
                        if (ready && !it.isPlaying) it.seekTo(it.currentPosition)
                    }
                }
                override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit
                override fun surfaceDestroyed(holder: SurfaceHolder) { updatePlayer { it.setDisplay(null) } }
            })
        }
        channel.setMethodCallHandler { call, result ->
            if (call.method == "dispose") {
                closePlayer()
                result.success(null)
                return@setMethodCallHandler
            }
            val current = player
            if (current == null) {
                result.success(mapOf("status" to "failed"))
            } else if (!ready) {
                result.success(mapOf("status" to "loading"))
            } else {
                try {
                    val duration = current.duration
                    if (duration <= 0) {
                        closePlayer()
                        result.success(mapOf("status" to "failed"))
                        return@setMethodCallHandler
                    }
                    var position = current.currentPosition.coerceIn(0, duration)
                    when (call.method) {
                        "play" -> {
                            if (position == duration) {
                                current.seekTo(0)
                                position = 0
                            }
                            current.start()
                            playing = true
                        }
                        "pause" -> {
                            current.pause()
                            playing = false
                        }
                        "seek" -> {
                            val target = mediaInteger(call.arguments)
                            if (target == null || target < 0 || target > duration) {
                                result.success(mapOf("status" to "failed"))
                                return@setMethodCallHandler
                            }
                            position = target.toInt()
                            current.seekTo(position)
                        }
                        "state" -> Unit
                        else -> { result.notImplemented(); return@setMethodCallHandler }
                    }
                    result.success(mapOf("status" to "ready", "duration" to duration,
                        "position" to position, "playing" to playing))
                } catch (_: IllegalStateException) {
                    closePlayer()
                    result.success(mapOf("status" to "failed"))
                }
            }
        }
        prepare()
    }

    private fun prepare() {
        try {
            val current = MediaPlayer()
            player = current
            current.setAudioAttributes(AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(if (video) AudioAttributes.CONTENT_TYPE_MOVIE else AudioAttributes.CONTENT_TYPE_MUSIC)
                .build())
            current.setOnPreparedListener { prepared ->
                updatePlayer(prepared) {
                    if (it.duration <= 0) {
                        closePlayer()
                        return@updatePlayer
                    }
                    ready = true
                    if (video) {
                        fitVideo(it)
                        it.seekTo(0)
                    }
                }
            }
            current.setOnVideoSizeChangedListener { changed, _, _ ->
                updatePlayer(changed, ::fitVideo)
            }
            current.setOnErrorListener { failed, _, _ ->
                if (player === failed) closePlayer()
                true
            }
            current.setOnCompletionListener { if (player === it) playing = false }
            current.setDataSource(source)
            current.prepareAsync()
        } catch (_: Exception) {
            closePlayer()
        }
    }

    private inline fun updatePlayer(current: MediaPlayer? = player, update: (MediaPlayer) -> Unit) {
        if (current == null || current !== player) return
        try {
            update(current)
        } catch (_: IllegalStateException) {
            if (current === player) closePlayer()
        }
    }

    private fun fitVideo(current: MediaPlayer) {
        val videoView = surface ?: return
        if (!ready || layout.width == 0 || layout.height == 0) return
        val sourceWidth = current.videoWidth
        val sourceHeight = current.videoHeight
        if (sourceWidth <= 0 || sourceHeight <= 0) return
        val scale = min(layout.width.toDouble() / sourceWidth, layout.height.toDouble() / sourceHeight)
        val width = (sourceWidth * scale).roundToInt().coerceAtLeast(1)
        val height = (sourceHeight * scale).roundToInt().coerceAtLeast(1)
        val params = videoView.layoutParams
        if (params.width == width && params.height == height) return
        videoView.layoutParams = FrameLayout.LayoutParams(width, height, Gravity.CENTER)
    }

    override fun getView(): View = layout

    private fun closePlayer() {
        ready = false
        playing = false
        val current = player
        player = null
        source.close()
        current?.release()
    }

    override fun dispose() {
        channel.setMethodCallHandler(null)
        closePlayer()
    }
}
