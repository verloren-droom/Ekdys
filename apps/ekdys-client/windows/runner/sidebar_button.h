#pragma once

#include <windows.h>
#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>
#include <optional>

class SidebarButton {
 public:
  SidebarButton(HWND window, flutter::BinaryMessenger* messenger);
  ~SidebarButton();

  int Height() const;
  std::optional<LRESULT> HandleMessage(UINT message, WPARAM wparam, LPARAM lparam);

 private:
  void Layout();
  void Draw(const DRAWITEMSTRUCT& item) const;
  HWND window_;
  HWND button_;
  flutter::MethodChannel<flutter::EncodableValue> channel_;
  bool visible_ = false;
  bool collapsed_ = false;
};
