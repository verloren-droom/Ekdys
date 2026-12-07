#include "flutter_window.h"

#include <algorithm>
#include <optional>

#include "flutter/generated_plugin_registrant.h"
#include "launch_at_login.h"

namespace {

constexpr int kMinimumContentWidth = 800;
constexpr int kMinimumContentHeight = 520;

void ApplyMinimumSize(HWND window, MINMAXINFO& limits) {
  const UINT dpi = GetDpiForWindow(window);
  if (dpi == 0) return;
  RECT frame{0, 0, MulDiv(kMinimumContentWidth, dpi, USER_DEFAULT_SCREEN_DPI),
             MulDiv(kMinimumContentHeight, dpi, USER_DEFAULT_SCREEN_DPI)};
  AdjustWindowRectExForDpi(&frame, GetWindowLong(window, GWL_STYLE), FALSE,
                           GetWindowLong(window, GWL_EXSTYLE), dpi);
  LONG width = frame.right - frame.left;
  LONG height = frame.bottom - frame.top;
  MONITORINFO monitor{};
  monitor.cbSize = sizeof(monitor);
  if (GetMonitorInfo(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &monitor)) {
    width = std::min(width, monitor.rcWork.right - monitor.rcWork.left);
    height = std::min(height, monitor.rcWork.bottom - monitor.rcWork.top);
  }
  limits.ptMinTrackSize.x = std::max(limits.ptMinTrackSize.x, width);
  limits.ptMinTrackSize.y = std::max(limits.ptMinTrackSize.y, height);
}

}  // namespace

FlutterWindow::FlutterWindow(const flutter::DartProject& project)
    : project_(project) {}

FlutterWindow::~FlutterWindow() {}

bool FlutterWindow::OnCreate() {
  if (!Win32Window::OnCreate()) {
    return false;
  }

  RECT frame = GetClientArea();

  // The size here must match the window dimensions to avoid unnecessary surface
  // creation / destruction in the startup path.
  flutter_controller_ = std::make_unique<flutter::FlutterViewController>(
      frame.right - frame.left, frame.bottom - frame.top, project_);
  // Ensure that basic setup of the controller was successful.
  if (!flutter_controller_->engine() || !flutter_controller_->view()) {
    return false;
  }
  RegisterPlugins(flutter_controller_->engine());
  tray_ = std::make_unique<DesktopTray>(GetHandle(), flutter_controller_->engine()->messenger());
  client_channel_ =
      std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
          flutter_controller_->engine()->messenger(), "app.ekdys/client",
          &flutter::StandardMethodCodec::GetInstance());
  client_channel_->SetMethodCallHandler([this](const auto& call, auto result) {
    if (call.method_name() == "getLaunchAtLogin") {
      if (call.arguments() && !call.arguments()->IsNull()) {
        result->Error("launch_at_login_invalid");
        return;
      }
      result->Success(flutter::EncodableValue(GetLaunchAtLogin()));
      return;
    }
    if (call.method_name() == "setLaunchAtLogin") {
      const auto* enabled = call.arguments() ? std::get_if<bool>(call.arguments())
                                             : nullptr;
      if (!enabled) {
        result->Error("launch_at_login_invalid");
        return;
      }
      if (const char* status = SetLaunchAtLogin(*enabled)) {
        result->Success(flutter::EncodableValue(status));
      } else {
        result->Error("launch_at_login_failed");
      }
      return;
    }
    if (call.method_name() != "setScreenPrivacy") {
      result->NotImplemented();
      return;
    }
    const auto* enabled = call.arguments() ? std::get_if<bool>(call.arguments())
                                           : nullptr;
    if (!enabled) {
      result->Error("screen_privacy_invalid");
      return;
    }
    const DWORD affinity = *enabled ? WDA_EXCLUDEFROMCAPTURE : WDA_NONE;
    if (!SetWindowDisplayAffinity(GetHandle(), affinity)) {
      result->Error("screen_privacy_unavailable");
      return;
    }
    result->Success();
  });
  SetChildContent(flutter_controller_->view()->GetNativeWindow());
  file_drop_ = FileDrop::Register(flutter_controller_->view()->GetNativeWindow(),
                                  flutter_controller_->engine()->messenger());

  flutter_controller_->engine()->SetNextFrameCallback([&]() {
    this->Show();
  });

  // Flutter can complete the first frame before the "show window" callback is
  // registered. The following call ensures a frame is pending to ensure the
  // window is shown. It is a no-op if the first frame hasn't completed yet.
  flutter_controller_->ForceRedraw();

  return true;
}

void FlutterWindow::OnDestroy() {
  if (file_drop_) {
    file_drop_->Unregister();
    file_drop_ = nullptr;
  }
  if (client_channel_) client_channel_->SetMethodCallHandler(nullptr);
  client_channel_.reset();
  tray_.reset();
  if (flutter_controller_) {
    flutter_controller_ = nullptr;
  }

  Win32Window::OnDestroy();
}

LRESULT
FlutterWindow::MessageHandler(HWND hwnd, UINT const message,
                              WPARAM const wparam,
                              LPARAM const lparam) noexcept {
  if (message == WM_GETMINMAXINFO) {
    const LRESULT result = Win32Window::MessageHandler(hwnd, message, wparam, lparam);
    ApplyMinimumSize(hwnd, *reinterpret_cast<MINMAXINFO*>(lparam));
    return result;
  }
  if (tray_ && tray_->HandleMessage(message, wparam, lparam)) return 0;
  // Give Flutter, including plugins, an opportunity to handle window messages.
  if (flutter_controller_) {
    std::optional<LRESULT> result =
        flutter_controller_->HandleTopLevelWindowProc(hwnd, message, wparam,
                                                      lparam);
    if (result) {
      return *result;
    }
  }

  switch (message) {
    case WM_FONTCHANGE:
      flutter_controller_->engine()->ReloadSystemFonts();
      break;
  }

  return Win32Window::MessageHandler(hwnd, message, wparam, lparam);
}
