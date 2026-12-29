#include "device_access.h"

#include <flutter/standard_method_codec.h>

#include <chrono>
#include <string>

#include "clipboard.h"
#include "desktop_tray.h"
#include "workspace_windows.h"

namespace {
using Value = flutter::EncodableValue;
using Fields = flutter::EncodableMap;
using Clock = std::chrono::steady_clock;
constexpr char kRead[] = "client.clipboard.read";
constexpr char kWrite[] = "client.clipboard.write";
constexpr char kNotify[] = "client.notification.show";

template <typename T>
const T* Field(const Fields& fields, const char* key) {
  const auto entry = fields.find(Value(key));
  return entry == fields.end() ? nullptr : std::get_if<T>(&entry->second);
}

bool Available(const DesktopTray& tray, const std::string& operation) {
  return operation == kRead || operation == kWrite ||
         (operation == kNotify && tray.CanNotify());
}

Value Respond(const char* status) {
  return Value(Fields{{Value("status"), Value(status)}});
}

Value Execute(const WorkspaceWindows& windows, DesktopTray& tray, const Fields& fields, bool authorize) {
  const auto* operation = Field<std::string>(fields, "capability");
  const auto* request = Field<std::string>(fields, "request");
  const auto* timeout = Field<int32_t>(fields, "timeoutMs");
  const auto* passive = Field<bool>(fields, "passive");
  if (!operation || !request || request->size() != 32 ||
      request->find_first_not_of("0123456789abcdef") != std::string::npos ||
      !timeout || *timeout < 1 || *timeout > 45000 ||
      (passive && !*passive)) return Respond("failed");
  if (passive && *operation != kNotify) return Respond("unavailable");
  // Only a passive notification has no foreground window to borrow.
  const HWND window = passive ? nullptr : windows.Active();
  if ((!passive && !window) || !Available(tray, *operation)) return Respond("unavailable");
  const size_t expected = 3u + (passive ? 1u : 0u) +
                          (!authorize && *operation != kRead ? 1u : 0u);
  if (fields.size() != expected) return Respond("failed");
  if (authorize) return Respond("authorized");

  const auto deadline = Clock::now() + std::chrono::milliseconds(*timeout);
  Value text;
  std::string status;
  if (*operation == kRead) {
    status = ReadClipboardText(window, text);
  } else if (*operation == kWrite) {
    const auto* value = Field<std::string>(fields, "text");
    if (!value) return Respond("failed");
    status = WriteClipboardText(window, *value);
  } else {
    const auto* labels = Field<flutter::EncodableList>(fields, "notification");
    if (!labels || labels->size() != 2) return Respond("failed");
    const auto* title = std::get_if<std::string>(&labels->front());
    const auto* body = std::get_if<std::string>(&labels->back());
    if (!title || !body) return Respond("failed");
    status = tray.Notify(*title, *body);
  }
  if (status != "ok") return Respond(status.c_str());
  const bool expired = Clock::now() >= deadline;
  if (expired || (!passive && windows.Active() != window)) {
    if (*operation != kRead) return Respond("unknown");
    return Respond(expired ? "timeout" : "cancelled");
  }
  if (*operation != kRead) return Respond("ok");
  Fields result{{Value("status"), Value("ok")}};
  result.emplace(Value("text"), std::move(text));
  return Value(std::move(result));
}
}  // namespace

std::unique_ptr<flutter::MethodChannel<Value>>
RegisterDeviceAccess(const WorkspaceWindows& windows, DesktopTray& tray, flutter::BinaryMessenger* messenger) {
  auto channel = std::make_unique<flutter::MethodChannel<Value>>(
      messenger, "app.ekdys/device", &flutter::StandardMethodCodec::GetInstance());
  channel->SetMethodCallHandler([&windows, &tray](const auto& call, auto result) {
    const auto& method = call.method_name();
    const auto* args = call.arguments();
    if (method == "available") {
      const auto* operation = args ? std::get_if<std::string>(args) : nullptr;
      result->Success(Value(operation && Available(tray, *operation)));
    } else if (method == "cancel") {
      // The window thread completes each operation within its method call.
      result->Success();
    } else if (method == "authorize" || method == "perform") {
      const auto* fields = args ? std::get_if<Fields>(args) : nullptr;
      result->Success(fields ? Execute(windows, tray, *fields, method == "authorize")
                             : Respond("failed"));
    } else {
      result->NotImplemented();
    }
  });
  return channel;
}
