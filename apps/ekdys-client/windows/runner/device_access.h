#ifndef RUNNER_DEVICE_ACCESS_H_
#define RUNNER_DEVICE_ACCESS_H_

#include <flutter/method_channel.h>
#include <windows.h>

#include <memory>

class DesktopTray;
class WorkspaceWindows;

std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>>
RegisterDeviceAccess(const WorkspaceWindows& windows, DesktopTray& tray, flutter::BinaryMessenger* messenger);

#endif  // RUNNER_DEVICE_ACCESS_H_
