#include "flutter_window.h"

#include <dwmapi.h>

#include "flutter/generated_plugin_registrant.h"
#include "clipboard.h"
#include "device_access.h"
#include "launch_at_login.h"

FlutterWindow::FlutterWindow(const std::vector<std::string>& arguments, bool preview)
    : Win32Window(preview ? Role::preview : Role::main), arguments_(arguments) {}

FlutterWindow::~FlutterWindow() {
  Destroy();
}

bool FlutterWindow::OnCreate() {
  std::vector<const char*> argv;
  argv.reserve(arguments_.size());
  for (const auto& argument : arguments_) argv.push_back(argument.c_str());
  FlutterDesktopEngineProperties project{};
  project.assets_path = L"data\\flutter_assets";
  project.icu_data_path = L"data\\icudtl.dat";
  project.aot_library_path = L"data\\app.so";
  project.dart_entrypoint_argc = static_cast<int>(argv.size());
  project.dart_entrypoint_argv = argv.data();
  const auto engine = FlutterDesktopEngineCreate(&project);
  if (!engine) return false;

  // The main controller consumes the engine even when creation fails.
  const auto frame = GetClientArea();
  if (!AttachView(FlutterDesktopViewControllerCreate(frame.right, frame.bottom, engine))) {
    return false;
  }
  registrar_ = std::make_unique<flutter::PluginRegistrar>(GetRegistrarForPlugin("Ekdys"));
  auto* messenger = registrar_->messenger();
  plugin_runtime_ = std::make_unique<PluginRuntime>(GetHandle(), messenger);
  if (role_ == Role::main) RegisterClientServices(messenger);
  return true;
}

FlutterDesktopPluginRegistrarRef FlutterWindow::GetRegistrarForPlugin(const std::string& name) {
  return FlutterDesktopEngineGetPluginRegistrar(Engine(), name.c_str());
}

void FlutterWindow::RegisterClientServices(flutter::BinaryMessenger* messenger) {
  RegisterPlugins(this);
  workspaces_ = std::make_shared<WorkspaceWindows>(*this, Engine(), messenger);
  sidebar_ = std::make_unique<SidebarButton>(GetHandle(), Content(), messenger);
  account_ = std::make_unique<AccountWindow>(GetHandle(), messenger);
  keyboard_ = std::make_unique<KeyboardPresence>(GetHandle(), messenger);
  media_ = std::make_unique<LocalMedia>(Engine(), messenger);
  tray_ = std::make_shared<DesktopTray>(GetHandle(), messenger);
  devices_ = RegisterDeviceAccess(*workspaces_, *tray_, messenger);
  client_channel_ =
      std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
          messenger, "app.ekdys/client",
          &flutter::StandardMethodCodec::GetInstance());
  client_channel_->SetMethodCallHandler([this](const auto& call, auto result) {
    if (HandleAttachmentClipboard(workspaces_->Active(), call, *result)) return;
    if (tray_->HandleNotification(call, *result)) return;
    if (call.method_name() == "reviewedDocumentMode") {
      result->Success(flutter::EncodableValue("local"));
      return;
    }
    if (call.method_name() == "openReviewedDocument" ||
        call.method_name() == "saveReviewedDocument" ||
        call.method_name() == "writeDocumentCopy") {
      review_document_.Start(GetHandle(), call.method_name(), call.arguments(), std::move(result));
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
    if (!workspaces_->SetPrivacy(*enabled)) {
      result->Error("screen_privacy_unavailable");
      return;
    }
    result->Success();
  });
}

void FlutterWindow::OnDestroy() {
  review_document_.Close();
  media_.reset();
  sidebar_.reset();
  account_.reset();
  plugin_runtime_.reset();
  keyboard_.reset();
  if (client_channel_) client_channel_->SetMethodCallHandler(nullptr);
  client_channel_.reset();
  if (devices_) devices_->SetMethodCallHandler(nullptr);
  devices_.reset();
  tray_.reset();
  workspaces_.reset();
  registrar_.reset();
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
  if (review_document_.HandleMessage(message)) return 0;
  if (tray_ && tray_->HandleMessage(message, wparam, lparam)) return 0;
  if (plugin_runtime_ && plugin_runtime_->HandleMessage(message)) return 0;
  if (workspaces_) {
    if (message == WM_SHOWWINDOW) workspaces_->SetVisible(wparam != 0);
    if (message == WM_ENABLE) workspaces_->SetEnabled(wparam != 0);
  }
  if (message == WM_FONTCHANGE && registrar_) {
    FlutterDesktopEngineReloadSystemFonts(Engine());
  }

  return Win32Window::MessageHandler(hwnd, message, wparam, lparam);
}
