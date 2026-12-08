#ifndef RUNNER_KEYBOARD_PRESENCE_H_
#define RUNNER_KEYBOARD_PRESENCE_H_

#include <windows.h>
#include <dbt.h>
#include <flutter/encodable_value.h>
#include <flutter/event_channel.h>

class KeyboardPresence {
 public:
  KeyboardPresence(HWND window, flutter::BinaryMessenger* messenger);
  ~KeyboardPresence();
  void Refresh();

 private:
  void Stop();
  flutter::EventChannel<flutter::EncodableValue> channel_;
  HDEVNOTIFY notification_ = nullptr;
  std::unique_ptr<flutter::EventSink<flutter::EncodableValue>> sink_;
};

#endif
