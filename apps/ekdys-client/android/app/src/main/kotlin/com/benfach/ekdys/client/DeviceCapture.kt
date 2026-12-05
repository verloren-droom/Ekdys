package com.benfach.ekdys.client

import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageFormat
import android.hardware.camera2.*
import android.media.*
import android.os.Handler
import android.os.Looper
import android.util.Base64
import java.io.ByteArrayOutputStream
import kotlin.math.max

/** Bounded in-memory captures; neither operation creates a file or emits device metadata. */
@SuppressLint("MissingPermission")
internal class DeviceCapture(
    private val activity: Activity,
    private val deliver: (String, Map<String, Any>) -> Unit,
) {
    private val handler = Handler(Looper.getMainLooper())
    private var active = true
    private var camera: CameraDevice? = null
    private var reader: ImageReader? = null
    private var session: CameraCaptureSession? = null
    private var recorder: AudioRecord? = null

    fun microphone() {
        val minimum = AudioRecord.getMinBufferSize(8000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        if (minimum <= 0) { fail("unavailable"); return }
        val mic = AudioRecord(MediaRecorder.AudioSource.MIC, 8000, AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT, max(minimum, 16000))
        recorder = mic
        if (mic.state != AudioRecord.STATE_INITIALIZED) { fail("unavailable"); return }
        mic.startRecording()
        if (mic.recordingState != AudioRecord.RECORDSTATE_RECORDING) { fail("failed"); return }
        val samples = ShortArray(8000)
        var offset = 0
        val read = object : Runnable {
            override fun run() {
                if (!active) return
                try {
                    val count = mic.read(samples, offset, samples.size - offset, AudioRecord.READ_NON_BLOCKING)
                    if (count < 0) { fail("failed"); return }
                    offset += count
                    if (offset < samples.size) { handler.postDelayed(this, 50); return }
                    val pcm = ByteArray(samples.size) { ((samples[it].toInt() shr 8) + 128).toByte() }
                    deliver("ok", mapOf("pcm" to Base64.encodeToString(pcm, Base64.NO_WRAP)))
                } catch (_: SecurityException) { fail("denied") }
                  catch (_: IllegalStateException) { fail("failed") }
            }
        }
        handler.postDelayed(read, 100)
    }

    fun photograph() {
        val manager = activity.getSystemService(CameraManager::class.java)
        try {
            val ids = manager.cameraIdList
            val id = ids.firstOrNull { manager.getCameraCharacteristics(it)
                .get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK } ?: ids.firstOrNull()
            if (id == null) { fail("unavailable"); return }
            val characteristics = manager.getCameraCharacteristics(id)
            val size = characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
                ?.getOutputSizes(ImageFormat.JPEG)?.filter { it.width <= 1280 && it.height <= 1280 }
                ?.minByOrNull { kotlin.math.abs(it.width * it.height - 640 * 480) }
            if (size == null) { fail("unavailable"); return }
            val images = ImageReader.newInstance(size.width, size.height, ImageFormat.JPEG, 1)
            reader = images
            images.setOnImageAvailableListener({
                if (!active) return@setOnImageAvailableListener
                try {
                    val preview = images.acquireLatestImage()?.use { image ->
                        val buffer = image.planes[0].buffer
                        if (buffer.remaining() !in 1..2097152) return@use null
                        val bytes = ByteArray(buffer.remaining()).also { buffer.get(it) }
                        preview(bytes)
                    }
                    if (preview == null) fail("failed")
                    else deliver("ok", mapOf("jpeg" to Base64.encodeToString(preview, Base64.NO_WRAP)))
                } catch (_: RuntimeException) { fail("failed") }
            }, handler)
            manager.openCamera(id, object : CameraDevice.StateCallback() {
                override fun onOpened(device: CameraDevice) {
                    if (!active) { device.close(); return }
                    camera = device
                    try {
                        device.createCaptureSession(listOf(images.surface), object : CameraCaptureSession.StateCallback() {
                            override fun onConfigured(capture: CameraCaptureSession) {
                                if (!active) { capture.close(); return }
                                session = capture
                                try {
                                    val frame = device.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE)
                                    frame.addTarget(images.surface)
                                    capture.capture(frame.build(), null, handler)
                                } catch (_: CameraAccessException) { fail("unavailable") }
                                  catch (_: RuntimeException) { fail("failed") }
                            }
                            override fun onConfigureFailed(capture: CameraCaptureSession) { capture.close(); fail("unavailable") }
                        }, handler)
                    } catch (_: CameraAccessException) { fail("unavailable") }
                      catch (_: RuntimeException) { fail("failed") }
                }
                override fun onDisconnected(device: CameraDevice) { device.close(); fail("unavailable") }
                override fun onError(device: CameraDevice, error: Int) { device.close(); fail("failed") }
            }, handler)
        } catch (_: CameraAccessException) { fail("unavailable") }
    }

    private fun preview(bytes: ByteArray): ByteArray? {
        val source = BitmapFactory.decodeByteArray(bytes, 0, bytes.size) ?: return null
        try {
            for (edge in listOf(240, 160, 96)) {
                val scale = minOf(1.0, edge.toDouble() / max(source.width, source.height))
                val image = Bitmap.createScaledBitmap(source, max(1, (source.width * scale).toInt()),
                    max(1, (source.height * scale).toInt()), true)
                try {
                    val output = ByteArrayOutputStream()
                    if (image.compress(Bitmap.CompressFormat.JPEG, 70, output) && output.size() <= 8192) {
                        return output.toByteArray()
                    }
                } finally { if (image !== source) image.recycle() }
            }
        } finally { source.recycle() }
        return null
    }

    private fun fail(status: String) { if (active) deliver(status, emptyMap()) }
    fun stop() {
        active = false
        handler.removeCallbacksAndMessages(null)
        session?.close()
        camera?.close()
        reader?.close()
        recorder?.release()
    }
}
