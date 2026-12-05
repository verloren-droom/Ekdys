package com.benfach.ekdys.client

import android.content.Context
import android.hardware.input.InputManager
import android.os.Handler
import android.os.Looper
import android.view.InputDevice
import io.flutter.plugin.common.EventChannel

/** Observes device presence only; no keys, text or permissions are collected. */
class KeyboardPresence(context: Context) : EventChannel.StreamHandler, InputManager.InputDeviceListener {
    private val manager = context.getSystemService(Context.INPUT_SERVICE) as InputManager
    private var sink: EventChannel.EventSink? = null

    override fun onListen(arguments: Any?, events: EventChannel.EventSink) {
        dispose()
        sink = events
        manager.registerInputDeviceListener(this, Handler(Looper.getMainLooper()))
        changed()
    }

    override fun onCancel(arguments: Any?) = dispose()

    fun dispose() {
        manager.unregisterInputDeviceListener(this)
        sink = null
    }

    private fun changed() {
        val connected = manager.inputDeviceIds.any { id ->
            val device = manager.getInputDevice(id)
            device != null && !device.isVirtual &&
                device.keyboardType == InputDevice.KEYBOARD_TYPE_ALPHABETIC &&
                device.supportsSource(InputDevice.SOURCE_KEYBOARD)
        }
        sink?.success(connected)
    }

    override fun onInputDeviceAdded(deviceId: Int) = changed()
    override fun onInputDeviceRemoved(deviceId: Int) = changed()
    override fun onInputDeviceChanged(deviceId: Int) = changed()
}
