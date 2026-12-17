#include "flutter_window.h"

#include <dwmapi.h>

#include <optional>

#include "flutter/generated_plugin_registrant.h"
#include "clipboard.h"
#include "device_access.h"
#include "launch_at_login.h"

FlutterWindow::FlutterWindow(const flutter::DartProject& project, bool preview)
    : Win32Window(preview), project_(project) {}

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
  plugin_runtime_ = std::make_unique<PluginRuntime>(
      GetHandle(), flutter_controller_->engine()->messenger());
  if (!preview_) RegisterClientServices();
  SetChildContent(flutter_controller_->view()->GetNativeWindow());
  flutter_controller_->engine()->SetNextFrameCallback([this]() { Show(); });
  flutter_controller_->ForceRedraw();
  return true;
}

void FlutterWindow::RegisterClientServices() {
  RegisterPlugins(flutter_controller_->engine());
  sidebar_ = std::make_unique<SidebarButton>(GetHandle(), flutter_controller_->engine()->messenger());
  account_ = std::make_unique<AccountWindow>(GetHandle(), flutter_controller_->engine()->messenger());
  keyboard_ = std::make_unique<KeyboardPresence>(GetHandle(), flutter_controller_->engine()->messenger());
  tray_ = std::make_unique<DesktopTray>(GetHandle(), flutter_controller_->engine()->messenger());
  devices_ = RegisterDeviceAccess(GetHandle(), *tray_, flutter_controller_->engine()->messenger());
  client_channel_ =
      std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
          flutter_controller_->engine()->messenger(), "app.ekdys/client",
          &flutter::StandardMethodCodec::GetInstance());
  client_channel_->SetMethodCallHandler([this](const auto& call, auto result) {
    if (HandleAttachmentClipboard(GetHandle(), call, *result)) return;
    if (tray_->HandleNotification(call, *result)) return;
    if (call.method_name() == "reviewedDocumentMode") {
      result->Success(flutter::EncodableValue("copy"));
      return;
    }
    if (call.method_name() == "writeDocumentCopy") {
      document_copy_.Start(GetHandle(), call.arguments(), std::move(result));
      return;
    }
    if (call.method_name() == "pluginDirectorySelection") {
      result->Success(flutter::EncodableValue("path"));
      return;
    }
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
    if (call.method_name() == "screenPrivacyCoverage") {
      BOOL composition = FALSE;
      if (GetHandle() &&
          SUCCEEDED(DwmIsCompositionEnabled(&composition)) && composition) {
        result->Success(flutter::EncodableValue("window"));
      } else {
        result->Success();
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
  file_drop_ = FileDrop::Register(flutter_controller_->view()->GetNativeWindow(),
                                  flutter_controller_->engine()->messenger());
}

void FlutterWindow::OnDestroy() {
  document_copy_.Close();
  sidebar_.reset();
  account_.reset();
  plugin_runtime_.reset();
  keyboard_.reset();
  if (file_drop_) {
    file_drop_->Unregister();
    file_drop_ = nullptr;
  }
  if (client_channel_) client_channel_->SetMethodCallHandler(nullptr);
  client_channel_.reset();
  if (devices_) devices_->SetMethodCallHandler(nullptr);
  devices_.reset();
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
  if (sidebar_) {
    if (auto result = sidebar_->HandleMessage(message, wparam, lparam)) return *result;
  }
  if (message == WM_GETMINMAXINFO) {
    return Win32Window::MessageHandler(hwnd, message, wparam, lparam);
  }
  // Restart Manager closes an app with session messages, including when the
  // window was previously hidden to the tray. The window owns the CLI job.
  if (message == WM_QUERYENDSESSION) return TRUE;
  if (message == WM_ENDSESSION) {
    if (wparam) DestroyWindow(hwnd);
    return 0;
  }
  if (keyboard_ && ((message == WM_DEVICECHANGE &&
                     (wparam == DBT_DEVICEARRIVAL || wparam == DBT_DEVICEREMOVECOMPLETE ||
                      wparam == DBT_DEVNODES_CHANGED)) ||
                    (message == WM_ACTIVATEAPP && wparam))) {
    keyboard_->Refresh();
  }
  if (account_ && account_->HandleMessage(message)) return 0;
  if (document_copy_.HandleMessage(message)) return 0;
  if (tray_ && tray_->HandleMessage(message, lparam)) return 0;
  if (plugin_runtime_ && plugin_runtime_->HandleMessage(message)) return 0;
  // Give Flutter, including plugins, an opportunity to handle window messages.
  if (flutter_controller_) {
    std::optional<LRESULT> result =
        flutter_controller_->HandleTopLevelWindowProc(hwnd, message, wparam,
                                                      lparam);
    if (result) {
      return *result;
    }
  }

  if (message == WM_FONTCHANGE && flutter_controller_ &&
      flutter_controller_->engine()) {
    flutter_controller_->engine()->ReloadSystemFonts();
  }

  return Win32Window::MessageHandler(hwnd, message, wparam, lparam);
}
