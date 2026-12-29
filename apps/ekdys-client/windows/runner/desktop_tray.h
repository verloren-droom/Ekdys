#ifndef RUNNER_DESKTOP_TRAY_H_
#define RUNNER_DESKTOP_TRAY_H_

#include <flutter/method_channel.h>
#include <windows.h>

#include <cstdint>
#include <memory>
#include <string>
#include <utility>
#include <vector>

class DesktopTray : public std::enable_shared_from_this<DesktopTray> {
 public:
  DesktopTray(HWND window, flutter::BinaryMessenger* messenger);
  ~DesktopTray();
  bool HandleMessage(UINT message, WPARAM wparam, LPARAM lparam);
  bool CanNotify() const;
  const char* Notify(const std::string& title, const std::string& body,
                     const std::string& kind = {});
  bool HandleNotification(const flutter::MethodCall<flutter::EncodableValue>& call,
                          flutter::MethodResult<flutter::EncodableValue>& result);

 private:
  void RemoveIcon();
  bool AddIcon();
  void Action(const char* action);
  void OpenMenu(POINT anchor);

  HWND window_;
  UINT taskbar_created_;
  bool visible_ = false;
  bool quit_requested_ = false;
  std::uint64_t menu_revision_ = 0;
  std::string notification_kind_;
  std::wstring labels_[4];
  std::wstring entries_label_;
  std::wstring account_label_;
  std::wstring switch_account_label_;
  std::string account_action_;
  std::string switch_account_action_;
  std::vector<std::pair<std::string, std::wstring>> entries_;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> channel_;
};

#endif
