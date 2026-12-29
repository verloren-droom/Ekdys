#pragma once

#include <flutter/method_channel.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Storage.Streams.h>

#include <memory>
#include <mutex>
#include <set>
#include <stop_token>

// The player owns access to Dart. Windows may create independent cursors on
// this stream, but closing the player invalidates every cursor and read.
class MediaSourceBytes : public std::enable_shared_from_this<MediaSourceBytes> {
 public:
  MediaSourceBytes(flutter::BinaryMessenger* messenger, int64_t id, int64_t length);
  winrt::Windows::Storage::Streams::IRandomAccessStream Open();
  void Close();
  winrt::Windows::Foundation::IAsyncOperation<uint32_t> Read(
      winrt::Windows::Storage::Streams::IBuffer buffer, uint64_t offset, uint32_t count,
      std::stop_token stop = {});
  const uint64_t size;

 private:
  struct Pending;
  const int64_t id_;
  winrt::apartment_context platform_;
  flutter::MethodChannel<flutter::EncodableValue> channel_;
  std::mutex mutex_;
  std::set<std::shared_ptr<Pending>> pending_;
  bool closed_ = false;
};
