#pragma once

#include <flutter_windows.h>
#include <flutter/method_channel.h>

#include <map>
#include <memory>

class LocalMedia {
 public:
  LocalMedia(FlutterDesktopEngineRef engine, flutter::BinaryMessenger* messenger);
  ~LocalMedia();

 private:
  class Player;
  flutter::MethodChannel<flutter::EncodableValue> channel_;
  std::map<int64_t, std::unique_ptr<Player>> players_;
};
