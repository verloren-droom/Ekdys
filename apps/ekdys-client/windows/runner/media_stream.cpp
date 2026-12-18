#include <windows.h>

#include "media_stream.h"

#include <flutter/method_result_functions.h>
#include <flutter/standard_method_codec.h>

#include <algorithm>
#include <mutex>

namespace {
using namespace winrt::Windows::Foundation;
using namespace winrt::Windows::Storage::Streams;
using Value = flutter::EncodableValue;

class Cursor : public winrt::implements<Cursor, IRandomAccessStream,
                                       IInputStream, IOutputStream, IClosable> {
 public:
  Cursor(std::shared_ptr<MediaSourceBytes> source, uint64_t position)
      : source_(std::move(source)), position_(position) {}

  bool CanRead() const { return true; }
  bool CanWrite() const { return false; }
  uint64_t Size() const { return source_->size; }
  void Size(uint64_t) { throw winrt::hresult_access_denied(); }
  uint64_t Position() {
    std::lock_guard lock(mutex_);
    return position_;
  }
  void Seek(uint64_t position) {
    std::lock_guard lock(mutex_);
    position_ = position;
    ++generation_;
  }
  void Close() {
    std::lock_guard lock(mutex_);
    closed_ = true;
    ++generation_;
  }
  IRandomAccessStream CloneStream() {
    return winrt::make<Cursor>(source_, Position());
  }
  IInputStream GetInputStreamAt(uint64_t offset) {
    return winrt::make<Cursor>(source_, offset).as<IInputStream>();
  }
  IOutputStream GetOutputStreamAt(uint64_t) { throw winrt::hresult_access_denied(); }
  IAsyncOperationWithProgress<uint32_t, uint32_t> WriteAsync(const IBuffer&) {
    throw winrt::hresult_access_denied();
  }
  IAsyncOperation<bool> FlushAsync() { throw winrt::hresult_access_denied(); }

  IAsyncOperationWithProgress<IBuffer, uint32_t> ReadAsync(
      IBuffer buffer, uint32_t count, InputStreamOptions options) {
    [[maybe_unused]] auto lifetime = get_strong();
    if (count > buffer.Capacity()) throw winrt::hresult_invalid_argument();
    const auto cancelled = co_await winrt::get_cancellation_token();
    auto progress = co_await winrt::get_progress_token();
    uint64_t generation;
    uint64_t start;
    {
      std::lock_guard lock(mutex_);
      if (closed_) throw winrt::hresult_illegal_method_call();
      generation = ++generation_;
      start = position_;
    }
    buffer.Length(0);
    if (start >= Size()) co_return buffer;
    count = static_cast<uint32_t>(std::min<uint64_t>(count, Size() - start));
    uint32_t used = 0;
    try {
      while (used < count) {
        const auto received = co_await source_->Read(buffer, start + used, count - used);
        used += received;
        {
          std::lock_guard lock(mutex_);
          if (generation != generation_ || cancelled()) throw winrt::hresult_canceled();
          buffer.Length(used);
          position_ = start + used;
        }
        progress(used);
        if (options == InputStreamOptions::Partial) break;
      }
    } catch (...) {
      // A later block may fail after earlier plaintext has already been copied.
      if (used) SecureZeroMemory(buffer.data(), used);
      buffer.Length(0);
      throw;
    }
    co_return buffer;
  }

 private:
  std::shared_ptr<MediaSourceBytes> source_;
  std::mutex mutex_;
  uint64_t position_;
  uint64_t generation_ = 0;
  bool closed_ = false;
};
}  // namespace

struct MediaSourceBytes::Pending {
  explicit Pending(const IBuffer& target)
      : buffer(target), destination(buffer.data() + buffer.Length()) {}
  IBuffer buffer;
  uint8_t* destination;
  winrt::handle ready{winrt::check_pointer(CreateEventW(nullptr, TRUE, FALSE, nullptr))};
  uint32_t received = 0;
};

MediaSourceBytes::MediaSourceBytes(flutter::BinaryMessenger* messenger,
                                   int64_t id, int64_t length)
    : size(static_cast<uint64_t>(length)),
      id_(id),
      channel_(messenger, "app.ekdys/media/source",
               &flutter::StandardMethodCodec::GetInstance()) {}

IRandomAccessStream MediaSourceBytes::Open() {
  return winrt::make<Cursor>(shared_from_this(), uint64_t{0});
}

void MediaSourceBytes::Close() {
  closed_ = true;
  for (const auto& request : pending_) SetEvent(request->ready.get());
  pending_.clear();
}

IAsyncOperation<uint32_t> MediaSourceBytes::Read(IBuffer buffer, uint64_t offset, uint32_t count) {
  [[maybe_unused]] auto lifetime = shared_from_this();
  // Only Dart calls and the pending set run on the window apartment. The
  // decoder resumes on the thread pool after the asynchronous reply.
  co_await platform_;
  if (closed_) throw winrt::hresult_canceled();
  auto request = std::make_shared<Pending>(buffer);
  // A messenger reply can outlive both the decoder and the window. It must
  // never keep the stream, the decoder's buffer or the wait handle alive.
  const auto finish = [weak = weak_from_this(), pending = std::weak_ptr(request),
                       count](const Value* response) {
    const auto owner = weak.lock();
    const auto read = pending.lock();
    if (!owner || !read || !owner->pending_.erase(read)) return;
    const auto* bytes = response ? std::get_if<std::vector<uint8_t>>(response) : nullptr;
    if (bytes && bytes->size() <= count) {
      read->received = static_cast<uint32_t>(bytes->size());
      std::copy(bytes->begin(), bytes->end(), read->destination);
    }
    SetEvent(read->ready.get());
  };
  auto args = std::make_unique<Value>(flutter::EncodableList{
      Value(id_), Value(static_cast<int64_t>(offset)), Value(static_cast<int64_t>(count))});
  auto result = std::make_unique<flutter::MethodResultFunctions<Value>>(
      finish, [finish](const auto&, const auto&, const Value*) { finish(nullptr); },
      [finish]() { finish(nullptr); });
  pending_.insert(request);
  try {
    channel_.InvokeMethod("read", std::move(args), std::move(result));
  } catch (...) {
    pending_.erase(request);
    throw;
  }
  co_await winrt::resume_on_signal(request->ready.get());
  if (!request->received) throw winrt::hresult_error(E_FAIL);
  co_return request->received;
}
