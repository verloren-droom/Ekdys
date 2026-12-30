#include "workspace_windows.h"

#include <flutter/method_result_functions.h>
#include <flutter/standard_method_codec.h>

#include <bit>
#include <utility>
#include <vector>

#include "utf8.h"

namespace {
using Value = flutter::EncodableValue;

// The pinned Windows embedder exports this borrowing constructor in
// flutter_windows_internal.h. The public constructor takes engine ownership.
using CreateView = FlutterDesktopViewControllerRef (*)(FlutterDesktopEngineRef,
                                                       const Win32Window::Size*);
CreateView ViewConstructor() {
  static const auto create = std::bit_cast<CreateView>(
      GetProcAddress(GetModuleHandleW(L"flutter_windows.dll"),
                     "FlutterDesktopEngineCreateViewController"));
  return create;
}
}  // namespace

class WorkspaceWindows::Workspace final : public Win32Window {
 public:
  explicit Workspace(WorkspaceWindows& owner)
      : Win32Window(Role::workspace), owner_(owner) {}

  bool closing = false;
  std::vector<std::unique_ptr<flutter::MethodResult<Value>>> close_results;

 protected:
  bool OnCreate() override {
    if (owner_.affinity_ != WDA_NONE &&
        !SetWindowDisplayAffinity(GetHandle(), owner_.affinity_)) return false;
    const RECT frame = GetClientArea();
    const Size size{static_cast<int>(frame.right), static_cast<int>(frame.bottom)};
    return AttachView(ViewConstructor()(owner_.engine_, &size));
  }

  LRESULT MessageHandler(HWND window, UINT message, WPARAM wparam,
                         LPARAM lparam) noexcept override {
    if (message == WM_CLOSE) {
      owner_.Close(*this);
      return 0;
    }
    return Win32Window::MessageHandler(window, message, wparam, lparam);
  }

 private:
  WorkspaceWindows& owner_;
};

WorkspaceWindows::WorkspaceWindows(Win32Window& main, FlutterDesktopEngineRef engine,
                                   flutter::BinaryMessenger* messenger)
    : main_(main.GetHandle()), engine_(engine),
      channel_(messenger, "app.ekdys/workspace-window",
               &flutter::StandardMethodCodec::GetInstance()),
      drops_(messenger) {
  drops_.Attach(main.ViewId(), main.Content());
  channel_.SetMethodCallHandler([this](const auto& call, auto result) {
    const auto& method = call.method_name();
    const auto* args = call.arguments();
    if (method == "supported") {
      result->Success(Value(ViewConstructor() != nullptr));
      return;
    }
    if (method == "open") {
      result->Success(Open(args));
      return;
    }
    if (method == "focusMain") {
      if (IsWindowEnabled(main_)) Win32Window::Activate(main_);
    } else if (method == "focus" || method == "close") {
      const auto it = children_.find(args ? args->TryGetLongValue().value_or(-1) : -1);
      if (it != children_.end()) {
        if (method == "close") {
          // A system close may already be waiting for the last Flutter frame.
          it->second->close_results.push_back(std::move(result));
          Close(*it->second);
          return;
        }
        if (!it->second->closing && IsWindowVisible(main_) && IsWindowEnabled(main_)) {
          Win32Window::Activate(it->second->GetHandle());
        }
      }
    } else {
      result->NotImplemented();
      return;
    }
    result->Success();
  });
}

WorkspaceWindows::~WorkspaceWindows() {
  channel_.SetMethodCallHandler(nullptr);
  while (!children_.empty()) {
    const auto id = children_.begin()->first;
    drops_.Detach(id);
    Release(id);
  }
}

Value WorkspaceWindows::Open(const Value* title) {
  const auto* text = title ? std::get_if<std::string>(title) : nullptr;
  if (!ViewConstructor() || !text || !IsWindowVisible(main_) ||
      !IsWindowEnabled(main_)) return Value();
  const auto label = Utf16FromUtf8(*text);
  if (label.empty()) return Value();
  auto window = std::make_unique<Workspace>(*this);
  if (!window->Create(label, {680, 480})) return Value();
  const auto id = window->ViewId();
  auto [it, added] = children_.try_emplace(id, std::move(window));
  if (!added) return Value();
  drops_.Attach(id, it->second->Content());
  it->second->Show();
  return Value(id);
}

void WorkspaceWindows::Close(Workspace& window) {
  if (window.closing) return;
  window.closing = true;
  const auto id = window.ViewId();
  drops_.Detach(id);
  ShowWindow(window.GetHandle(), SW_HIDE);
  if (IsWindowVisible(main_) && IsWindowEnabled(main_)) Win32Window::Activate(main_);

  // The application may exit before Dart finishes retiring the last frame.
  auto release = [owner = weak_from_this(), id]() {
    if (auto windows = owner.lock()) windows->Release(id);
  };
  channel_.InvokeMethod("detach", std::make_unique<Value>(id),
      std::make_unique<flutter::MethodResultFunctions<Value>>(
          [release](const Value*) { release(); },
          [release](const auto&, const auto&, const Value*) { release(); },
          release));
}

void WorkspaceWindows::Release(int64_t id) {
  auto it = children_.find(id);
  if (it == children_.end()) return;
  auto replies = std::move(it->second->close_results);
  children_.erase(it);
  for (auto& reply : replies) reply->Success();
}

HWND WorkspaceWindows::Active() const {
  const auto active = GetForegroundWindow();
  if (!active || !IsWindowVisible(active) || !IsWindowEnabled(active) ||
      IsIconic(active)) return nullptr;
  if (active == main_) return main_;
  for (const auto& entry : children_) {
    if (!entry.second->closing && entry.second->GetHandle() == active) return active;
  }
  return nullptr;
}

bool WorkspaceWindows::SetPrivacy(bool enabled) {
  const DWORD next = enabled ? WDA_EXCLUDEFROMCAPTURE : WDA_NONE;
  // Update the main window last. If rollback cannot restore protection,
  // retire the affected workspace before returning the failure to Dart.
  auto it = children_.begin();
  for (; it != children_.end(); ++it) {
    if (!it->second->closing && !SetWindowDisplayAffinity(it->second->GetHandle(), next)) break;
  }
  if (it == children_.end() && SetWindowDisplayAffinity(main_, next)) {
    affinity_ = next;
    return true;
  }
  for (auto changed = children_.begin(); changed != it; ++changed) {
    auto& child = *changed->second;
    if (!child.closing && !SetWindowDisplayAffinity(child.GetHandle(), affinity_)) Close(child);
  }
  return false;
}

void WorkspaceWindows::SetVisible(bool visible) {
  for (const auto& entry : children_) {
    if (!entry.second->closing) {
      ShowWindow(entry.second->GetHandle(), visible ? SW_SHOWNA : SW_HIDE);
    }
  }
}

void WorkspaceWindows::SetEnabled(bool enabled) {
  for (const auto& entry : children_) {
    if (!entry.second->closing) EnableWindow(entry.second->GetHandle(), enabled);
  }
}
