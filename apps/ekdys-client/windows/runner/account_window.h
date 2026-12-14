#ifndef EKDYS_WINDOWS_ACCOUNT_WINDOW_H_
#define EKDYS_WINDOWS_ACCOUNT_WINDOW_H_

#include <windows.h>
#include <flutter/binary_messenger.h>
#include <memory>

class AccountWindow {
 public:
  AccountWindow(HWND window, flutter::BinaryMessenger* messenger);
  ~AccountWindow();
  bool HandleMessage(UINT message);
  bool HandleDialog(MSG* message) const;

 private:
  class State;
  std::unique_ptr<State> state_;
};

#endif  // EKDYS_WINDOWS_ACCOUNT_WINDOW_H_
