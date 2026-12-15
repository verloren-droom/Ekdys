#include "../../desktop/account_ffi.h"
#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <flutter_windows.h>
#include <windows.h>
#include <ole2.h>
#include <shellapi.h>
#include <shobjidl.h>
#include <io.h>

#include <cstdio>
#include <iostream>
#include <memory>
#include <vector>

#include "flutter_window.h"
#include "utf8.h"

namespace {
enum class InstanceResult { acquired, activated, failed };

void AttachDiagnosticConsole() {
  if (AttachConsole(ATTACH_PARENT_PROCESS) || !IsDebuggerPresent() ||
      !AllocConsole()) {
    return;
  }
  FILE* console_stream = nullptr;
  if (freopen_s(&console_stream, "CONOUT$", "w", stdout) == 0) {
    _dup2(_fileno(console_stream), 1);
  }
  if (freopen_s(&console_stream, "CONOUT$", "w", stderr) == 0) {
    _dup2(_fileno(console_stream), 2);
  }
  std::ios::sync_with_stdio();
  FlutterDesktopResyncOutputStreams();
}

std::vector<std::string> ReadFlutterEntrypointArguments() {
  int count = 0;
  const std::unique_ptr<wchar_t*, decltype(&LocalFree)> arguments(
      CommandLineToArgvW(GetCommandLineW(), &count), LocalFree);
  std::vector<std::string> result;
  if (arguments && count > 1) {
    result.reserve(count - 1);
    for (int index = 1; index < count; ++index) {
      result.push_back(Utf8FromUtf16(arguments.get()[index]));
    }
  }
  return result;
}

InstanceResult AcquireInstance(HANDLE mutex) {
  const ULONGLONG deadline = GetTickCount64() + 5000;
  DWORD wait_ms = 0;
  do {
    switch (WaitForSingleObject(mutex, wait_ms)) {
      case WAIT_OBJECT_0:
      case WAIT_ABANDONED:
        return InstanceResult::acquired;
      case WAIT_TIMEOUT:
        break;
      default:
        return InstanceResult::failed;
    }
    if (Win32Window::RequestActivation()) return InstanceResult::activated;
    // The owner can still be starting, or can exit before creating a window.
    wait_ms = 50;
  } while (GetTickCount64() < deadline);
  return InstanceResult::failed;
}

int RunClient(const std::vector<std::string>& arguments, bool preview) {
  ekdys::AccountInputProtected();
  if (!preview) AttachDiagnosticConsole();

  // Initialize COM, so that it is available for use in the library and/or
  // plugins.
  if (FAILED(OleInitialize(nullptr))) return EXIT_FAILURE;

  SetCurrentProcessExplicitAppUserModelID(L"com.benfach.ekdys.client");

  flutter::DartProject project(L"data");

  project.set_dart_entrypoint_arguments(arguments);

  FlutterWindow window(project, preview);
  const Win32Window::Size size = preview ? Win32Window::Size{680, 580}
                                         : Win32Window::Size{1280, 720};
  if (!window.Create(L"Ekdys", size)) {
    window.Destroy();
    OleUninitialize();
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  BOOL message_status;
  while ((message_status = ::GetMessage(&msg, nullptr, 0, 0)) > 0) {
    if (window.HandleDialog(&msg)) continue;
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  window.Destroy();
  OleUninitialize();
  return message_status == 0 ? EXIT_SUCCESS : EXIT_FAILURE;
}
}  // namespace

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                     _In_ wchar_t* command_line, _In_ int show_command) {
  const auto arguments = ReadFlutterEntrypointArguments();
  if (arguments.size() == 1 && arguments.front() == "--plugin-preview") {
    return RunClient(arguments, true);
  }
  const std::unique_ptr<void, decltype(&CloseHandle)> mutex(
      CreateMutexW(nullptr, FALSE, L"Local\\app.ekdys.client"), CloseHandle);
  if (!mutex) return EXIT_FAILURE;
  switch (AcquireInstance(mutex.get())) {
    case InstanceResult::activated:
      return EXIT_SUCCESS;
    case InstanceResult::failed:
      return EXIT_FAILURE;
    case InstanceResult::acquired:
      break;
  }
  const int result = RunClient(arguments, false);
  ReleaseMutex(mutex.get());
  return result;
}
