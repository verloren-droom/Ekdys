#ifndef EKDYS_WINDOWS_PLUGIN_RUNTIME_H_
#define EKDYS_WINDOWS_PLUGIN_RUNTIME_H_

#include <windows.h>

#include <flutter/binary_messenger.h>

#include <memory>

class PluginRuntime {
 public:
  PluginRuntime(HWND window, flutter::BinaryMessenger* messenger);
  ~PluginRuntime();

  bool HandleMessage(UINT message);

 private:
  class State;
  std::unique_ptr<State> state_;
};

#endif  // EKDYS_WINDOWS_PLUGIN_RUNTIME_H_
