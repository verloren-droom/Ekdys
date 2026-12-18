#ifndef RUNNER_FLUTTER_WINDOW_H_
#define RUNNER_FLUTTER_WINDOW_H_

#include <flutter/plugin_registrar.h>
#include <flutter/plugin_registry.h>
#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>

#include <memory>
#include <vector>

#include "win32_window.h"
#include "account_window.h"
#include "desktop_tray.h"
#include "review_document.h"
#include "workspace_windows.h"
#include "keyboard_presence.h"
#include "local_media.h"
#include "plugin_runtime.h"
#include "sidebar_button.h"

class FlutterWindow final : public Win32Window, private flutter::PluginRegistry {
 public:
  FlutterWindow(const std::vector<std::string>& arguments, bool preview);
  ~FlutterWindow() override;
  bool HandleDialog(MSG* message) const { return account_ && account_->HandleDialog(message); }

 protected:
  // Win32Window:
  bool OnCreate() override;
  int CaptionHeight() const override { return sidebar_ ? sidebar_->Height() : 0; }
  void OnDestroy() override;
  LRESULT MessageHandler(HWND window, UINT const message, WPARAM const wparam,
                         LPARAM const lparam) noexcept override;

 private:
  FlutterDesktopPluginRegistrarRef GetRegistrarForPlugin(const std::string& name) override;
  void RegisterClientServices(flutter::BinaryMessenger* messenger);

  const std::vector<std::string>& arguments_;
  std::unique_ptr<flutter::PluginRegistrar> registrar_;
  std::shared_ptr<WorkspaceWindows> workspaces_;
  std::unique_ptr<SidebarButton> sidebar_;
  std::unique_ptr<AccountWindow> account_;
  std::unique_ptr<DesktopTray> tray_;
  ReviewDocument review_document_;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> devices_;
  std::unique_ptr<KeyboardPresence> keyboard_;
  std::unique_ptr<LocalMedia> media_;
  std::unique_ptr<PluginRuntime> plugin_runtime_;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> client_channel_;
};

#endif  // RUNNER_FLUTTER_WINDOW_H_
