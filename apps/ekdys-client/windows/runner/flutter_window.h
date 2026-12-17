#ifndef RUNNER_FLUTTER_WINDOW_H_
#define RUNNER_FLUTTER_WINDOW_H_

#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>

#include <memory>

#include "win32_window.h"
#include "account_window.h"
#include "desktop_tray.h"
#include "document_copy.h"
#include "file_drop.h"
#include "keyboard_presence.h"
#include "plugin_runtime.h"
#include "sidebar_button.h"

// A window that does nothing but host a Flutter view.
class FlutterWindow : public Win32Window {
 public:
  // Creates a new FlutterWindow hosting a Flutter view running |project|.
  FlutterWindow(const flutter::DartProject& project, bool preview);
  virtual ~FlutterWindow();
  bool HandleDialog(MSG* message) const { return account_ && account_->HandleDialog(message); }

 protected:
  // Win32Window:
  bool OnCreate() override;
  int CaptionHeight() const override { return sidebar_ ? sidebar_->Height() : 0; }
  void OnDestroy() override;
  LRESULT MessageHandler(HWND window, UINT const message, WPARAM const wparam,
                         LPARAM const lparam) noexcept override;

 private:
  void RegisterClientServices();

  // The project to run.
  flutter::DartProject project_;

  // The Flutter instance hosted by this window.
  std::unique_ptr<flutter::FlutterViewController> flutter_controller_;
  std::unique_ptr<SidebarButton> sidebar_;
  std::unique_ptr<AccountWindow> account_;
  std::unique_ptr<DesktopTray> tray_;
  DocumentCopy document_copy_;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> devices_;
  std::unique_ptr<KeyboardPresence> keyboard_;
  std::unique_ptr<PluginRuntime> plugin_runtime_;
  FileDrop* file_drop_ = nullptr;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> client_channel_;
};

#endif  // RUNNER_FLUTTER_WINDOW_H_
