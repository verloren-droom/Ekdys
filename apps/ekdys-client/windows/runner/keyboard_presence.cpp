#include "keyboard_presence.h"

#include <setupapi.h>
// Instantiate the SDK interface identifier in this translation unit.
#include <initguid.h>
#include <ntddkbd.h>
#include <flutter/event_stream_handler_functions.h>
#include <flutter/standard_method_codec.h>

using Value = flutter::EncodableValue;
using StreamError = std::unique_ptr<flutter::StreamHandlerError<Value>>;

KeyboardPresence::KeyboardPresence(HWND window, flutter::BinaryMessenger* messenger)
    : channel_(messenger, "app.ekdys/keyboard", &flutter::StandardMethodCodec::GetInstance()) {
  channel_.SetStreamHandler(std::make_unique<flutter::StreamHandlerFunctions<Value>>(
      [this, window](const Value*, std::unique_ptr<flutter::EventSink<Value>> sink) -> StreamError {
        Stop();
        DEV_BROADCAST_DEVICEINTERFACE_W filter{};
        filter.dbcc_size = sizeof(filter);
        filter.dbcc_devicetype = DBT_DEVTYP_DEVICEINTERFACE;
        filter.dbcc_classguid = GUID_DEVINTERFACE_KEYBOARD;
        notification_ = RegisterDeviceNotificationW(window, &filter, DEVICE_NOTIFY_WINDOW_HANDLE);
        sink_ = std::move(sink);
        Refresh();
        return nullptr;
      },
      [this](const Value*) -> StreamError {
        Stop();
        return nullptr;
      }));
}

void KeyboardPresence::Refresh() {
  if (!sink_) return;
  bool present = false;
  if (notification_) {
    HDEVINFO devices = SetupDiGetClassDevsW(&GUID_DEVINTERFACE_KEYBOARD, nullptr, nullptr,
                                            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
    if (devices != INVALID_HANDLE_VALUE) {
      SP_DEVICE_INTERFACE_DATA info{};
      info.cbSize = sizeof(info);
      present = SetupDiEnumDeviceInterfaces(devices, nullptr, &GUID_DEVINTERFACE_KEYBOARD, 0, &info) != FALSE;
      SetupDiDestroyDeviceInfoList(devices);
    }
  }
  sink_->Success(Value(present));
}

void KeyboardPresence::Stop() {
  sink_.reset();
  if (notification_) UnregisterDeviceNotification(notification_);
  notification_ = nullptr;
}

KeyboardPresence::~KeyboardPresence() {
  channel_.SetStreamHandler(nullptr);
  Stop();
}
