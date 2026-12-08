#include "attachment_clipboard.h"

#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include "../../desktop/attachment_clipboard_data.h"

namespace {
using namespace attachment_clipboard;

struct Formats {
  UINT attachment = RegisterClipboardFormatW(L"app.ekdys.attachment.v1");
  UINT history = RegisterClipboardFormatW(L"CanIncludeInClipboardHistory");
  UINT cloud = RegisterClipboardFormatW(L"CanUploadToCloudClipboard");
  UINT monitor =
      RegisterClipboardFormatW(L"ExcludeClipboardContentFromMonitorProcessing");
  UINT png = RegisterClipboardFormatW(L"PNG");

  bool Available() const { return attachment && history && cloud && monitor; }
};

class ClipboardAccess {
 public:
  explicit ClipboardAccess(HWND owner)
      : opened_(GetForegroundWindow() == owner && IsWindowEnabled(owner) &&
                OpenClipboard(owner)) {}
  ClipboardAccess(const ClipboardAccess&) = delete;
  ClipboardAccess& operator=(const ClipboardAccess&) = delete;
  ~ClipboardAccess() {
    if (opened_) CloseClipboard();
  }
  explicit operator bool() const { return opened_; }

 private:
  bool opened_;
};

struct ClipboardMemoryDeleter {
  void operator()(HGLOBAL value) const { GlobalFree(value); }
};
using ClipboardMemory = std::unique_ptr<void, ClipboardMemoryDeleter>;

class LockedMemory {
 public:
  explicit LockedMemory(HGLOBAL value)
      : value_(value),
        bytes_(value ? static_cast<uint8_t*>(GlobalLock(value)) : nullptr) {}
  LockedMemory(const LockedMemory&) = delete;
  LockedMemory& operator=(const LockedMemory&) = delete;
  ~LockedMemory() {
    if (bytes_) GlobalUnlock(value_);
  }
  uint8_t* bytes() const { return bytes_; }

 private:
  HGLOBAL value_;
  uint8_t* bytes_;
};

bool ValidName(std::string_view name) {
  return name.size() <= kNameLimit &&
         (name.empty() ||
          (name.find('\0') == std::string_view::npos &&
           MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, name.data(),
                               static_cast<int>(name.size()), nullptr, 0) > 0));
}

bool Publish(UINT format, ClipboardMemory& memory) {
  if (!SetClipboardData(format, memory.get())) return false;
  memory.release();
  return true;
}

bool Copy(HWND window, const Formats& formats,
          const flutter::EncodableValue* arguments) {
  const auto* fields =
      arguments ? std::get_if<flutter::EncodableMap>(arguments) : nullptr;
  if (!fields || fields->size() != 2 || !formats.Available()) return false;
  const auto body = fields->find(flutter::EncodableValue("bytes"));
  const auto name = fields->find(flutter::EncodableValue("name"));
  if (body == fields->end() || name == fields->end()) return false;
  const auto* bytes = std::get_if<std::vector<uint8_t>>(&body->second);
  const auto* label = std::get_if<std::string>(&name->second);
  if (!bytes || bytes->empty() || bytes->size() > kAttachmentLimit ||
      (label ? label->empty() || !ValidName(*label) : !name->second.IsNull()))
    return false;
  const Attachment payload{bytes->data(), bytes->size(),
                           label ? label->data() : nullptr,
                           label ? label->size() : 0};
  const size_t length = EncodedSize(payload);
  ClipboardMemory data(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, length));
  ClipboardMemory history(
      GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, sizeof(DWORD)));
  ClipboardMemory cloud(
      GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, sizeof(DWORD)));
  ClipboardMemory monitor(
      GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, sizeof(DWORD)));
  if (!data || !history || !cloud || !monitor) return false;
  ClipboardAccess clipboard(window);
  if (!clipboard || !EmptyClipboard() || !Publish(formats.history, history) ||
      !Publish(formats.cloud, cloud) || !Publish(formats.monitor, monitor))
    return false;
  {
    LockedMemory locked(data.get());
    if (!locked.bytes()) return false;
    Encode(locked.bytes(), payload);
    // Win32 requires the movable block to be unlocked at SetClipboardData.
  }
  if (Publish(formats.attachment, data)) return true;
  {
    LockedMemory locked(data.get());
    if (locked.bytes()) SecureZeroMemory(locked.bytes(), length);
  }
  return false;
}

bool ReadClipboard(HWND window, const Formats& formats,
                   flutter::EncodableValue& result) {
  ClipboardAccess clipboard(window);
  if (!clipboard) return true;
  const bool attachment =
      formats.attachment && IsClipboardFormatAvailable(formats.attachment);
  const UINT format = attachment ? formats.attachment : formats.png;
  if (!format || (!attachment && !IsClipboardFormatAvailable(format)))
    return true;
  const auto memory = GetClipboardData(format);
  const size_t size = memory ? GlobalSize(memory) : 0;
  // GlobalSize can report allocator padding beyond the requested size.
  constexpr size_t padding = MEMORY_ALLOCATION_ALIGNMENT - 1;
  const size_t limit =
      attachment ? kHeaderSize + kAttachmentLimit + kNameLimit + padding
                 : kImageLimit;
  if (size == 0 || size > limit) return false;
  LockedMemory locked(memory);
  const auto* bytes = locked.bytes();
  if (!bytes) return false;
  Attachment payload{bytes, size, nullptr, 0};
  if (attachment && (!Decode(bytes, size, payload, padding) ||
                     !ValidName({payload.name, payload.name_size}))) {
    return false;
  }
  flutter::EncodableMap attachment_data;
  attachment_data.emplace(flutter::EncodableValue("bytes"),
                          flutter::EncodableValue(std::vector<uint8_t>(
                              payload.bytes, payload.bytes + payload.size)));
  if (payload.name_size)
    attachment_data.emplace(
        flutter::EncodableValue("name"),
        flutter::EncodableValue(std::string(payload.name, payload.name_size)));
  result = flutter::EncodableValue(std::move(attachment_data));
  return true;
}

}  // namespace

bool HandleAttachmentClipboard(
    HWND window, const flutter::MethodCall<flutter::EncodableValue>& call,
    flutter::MethodResult<flutter::EncodableValue>& result) {
  const auto& method = call.method_name();
  if (method != "attachmentClipboardLimit" && method != "copyLocalAttachment" &&
      method != "pasteLocalAttachment")
    return false;
  static const Formats formats;
  const auto* arguments = call.arguments();
  if (method == "copyLocalAttachment") {
    result.Success(flutter::EncodableValue(Copy(window, formats, arguments)));
  } else if (arguments && !arguments->IsNull()) {
    result.Error("local_attachment_invalid");
  } else if (method == "attachmentClipboardLimit") {
    if (formats.Available())
      result.Success(flutter::EncodableValue(
          static_cast<int32_t>(attachment_clipboard::kAttachmentLimit)));
    else
      result.Success();
  } else {
    flutter::EncodableValue attachment;
    if (ReadClipboard(window, formats, attachment)) {
      result.Success(attachment);
    } else {
      result.Error("local_attachment_invalid");
    }
  }
  return true;
}
