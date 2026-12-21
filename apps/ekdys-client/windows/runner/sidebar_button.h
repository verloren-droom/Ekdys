#pragma once

#include <windows.h>
#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>
#include <optional>

class SidebarButton {
 public:
  SidebarButton(HWND window, HWND content, flutter::BinaryMessenger* messenger);
  ~SidebarButton();

  int Height() const { return visible_ ? height_ : 0; }
  std::optional<LRESULT> HandleMessage(UINT message, WPARAM wparam, LPARAM lparam);

 private:
  bool SetVisible(bool visible);
  bool Layout();
  std::optional<LRESULT> HitTest(LPARAM lparam) const;
  void Draw(const DRAWITEMSTRUCT& item) const;
  HWND window_;
  HWND content_;
  HWND button_;
  flutter::MethodChannel<flutter::EncodableValue> channel_;
  bool visible_ = false;
  bool collapsed_ = false;
  int height_ = 0;
  int border_ = 0;
  RECT button_bounds_{};
};
