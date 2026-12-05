package com.benfach.ekdys.client

import android.content.Context
import android.media.AudioAttributes
import android.media.MediaDataSource
import android.media.MediaPlayer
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

internal class LocalMediaPlayback(private val messenger: BinaryMessenger) :
    PlatformViewFactory(StandardMessageCodec.INSTANCE) {
    companion object {
        const val maximumBytes = 512 * 1024
    }

    override fun create(context: Context, viewId: Int, args: Any?): PlatformView {
        val params = args as? Map<*, *>
        val bytes = params?.get("bytes") as? ByteArray
        val format = params?.get("format")
        val channel = MethodChannel(messenger, "app.ekdys/media/$viewId")
        if (bytes == null || bytes.size !in 1..maximumBytes || (format != "video" && format != "audio")) {
            bytes?.fill(0)
            return object : PlatformView {
                private val empty = View(context)
                init { channel.setMethodCallHandler { _, result -> result.success(mapOf("status" to "failed")) } }
                override fun getView() = empty
                override fun dispose() { channel.setMethodCallHandler(null) }
            }
        }
        return PlaybackView(context, bytes, format == "video", channel)
    }
}

private class MediaBytes(private val bytes: ByteArray) : MediaDataSource() {
    private var closed = false

    @Synchronized
    override fun getSize(): Long = if (closed) 0 else bytes.size.toLong()

    @Synchronized
    override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
        if (closed || position < 0 || position >= bytes.size || offset < 0 ||
            offset > buffer.size || size < 0 || size > buffer.size - offset
        ) return -1
        val start = position.toInt()
        val count = min(bytes.size - start, size)
        bytes.copyInto(buffer, offset, start, start + count)
        return count
    }

    @Synchronized
    override fun close() {
        if (!closed) bytes.fill(0)
        closed = true
    }
}

private class PlaybackView(
    context: Context,
    bytes: ByteArray,
    private val video: Boolean,
    private val channel: MethodChannel,
) : PlatformView {
    private val source = MediaBytes(bytes)
    private val layout = FrameLayout(context)
    private val surface = if (video) SurfaceView(context) else null
    private var player: MediaPlayer? = null
    private var ready = false
    private var playing = false

    init {
        if (surface != null) {
            layout.addView(surface, FrameLayout.LayoutParams(-1, -1, Gravity.CENTER))
            layout.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> fitVideo() }
            surface.holder.addCallback(object : SurfaceHolder.Callback {
                override fun surfaceCreated(holder: SurfaceHolder) {
                    player?.setDisplay(holder)
                    if (ready && player?.isPlaying == false) {
                        player?.let { it.seekTo(it.currentPosition) }
                    }
                }
                override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit
                override fun surfaceDestroyed(holder: SurfaceHolder) { player?.setDisplay(null) }
            })
        }
        channel.setMethodCallHandler { call, result ->
            val current = player
            if (current == null) {
                result.success(mapOf("status" to "failed"))
            } else if (!ready) {
                result.success(mapOf("status" to "loading"))
            } else {
                try {
                    val duration = current.duration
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
                            val target = call.arguments as? Int
                            if (target != null && target in 0..duration) current.seekTo(target)
                        }
                        "state" -> Unit
                        else -> { result.notImplemented(); return@setMethodCallHandler }
                    }
                    val seek = (call.arguments as? Int)?.takeIf { call.method == "seek" && it in 0..duration }
                    result.success(mapOf("status" to "ready", "duration" to duration,
                        "position" to (seek ?: position), "playing" to playing))
                } catch (_: IllegalStateException) {
                    closePlayer()
                    result.success(mapOf("status" to "failed"))
                }
            }
        }
        prepare()
    }

    private fun prepare() {
        val current = MediaPlayer()
        player = current
        try {
            current.setAudioAttributes(AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(if (video) AudioAttributes.CONTENT_TYPE_MOVIE else AudioAttributes.CONTENT_TYPE_MUSIC)
                .build())
            current.setOnPreparedListener {
                if (player !== it) return@setOnPreparedListener
                if (it.duration !in 1..30_000 ||
                    (video && (it.videoWidth !in 1..1280 || it.videoHeight !in 1..1280 ||
                        min(it.videoWidth, it.videoHeight) > 720))) {
                    closePlayer()
                    return@setOnPreparedListener
                }
                ready = true
                if (video) {
                    fitVideo()
                    it.seekTo(0)
                }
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

    private fun fitVideo() {
        val videoView = surface ?: return
        val current = player ?: return
        if (!ready || layout.width == 0 || layout.height == 0) return
        val scale = min(layout.width.toDouble() / current.videoWidth, layout.height.toDouble() / current.videoHeight)
        val width = (current.videoWidth * scale).roundToInt()
        val height = (current.videoHeight * scale).roundToInt()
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
        current?.release()
        source.close()
    }

    override fun dispose() {
        channel.setMethodCallHandler(null)
        closePlayer()
    }
}
