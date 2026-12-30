#ifndef RUNNER_WORKSPACE_WINDOWS_H_
#define RUNNER_WORKSPACE_WINDOWS_H_

#include <flutter_windows.h>
#include <flutter/method_channel.h>

#include <map>
#include <memory>

#include "file_drop.h"
#include "win32_window.h"

class WorkspaceWindows final : public std::enable_shared_from_this<WorkspaceWindows> {
 public:
  WorkspaceWindows(Win32Window& main, FlutterDesktopEngineRef engine,
                   flutter::BinaryMessenger* messenger);
  ~WorkspaceWindows();

  HWND Active() const;
  bool SetPrivacy(bool enabled);
  void SetVisible(bool visible);
  void SetEnabled(bool enabled);

 private:
  class Workspace;
  flutter::EncodableValue Open(const flutter::EncodableValue* title);
  void Close(Workspace& window);
  void Release(int64_t id);

  const HWND main_;
  const FlutterDesktopEngineRef engine_;
  flutter::MethodChannel<flutter::EncodableValue> channel_;
  FileDrop drops_;
  std::map<int64_t, std::unique_ptr<Workspace>> children_;
  DWORD affinity_ = WDA_NONE;
};

#endif  // RUNNER_WORKSPACE_WINDOWS_H_
