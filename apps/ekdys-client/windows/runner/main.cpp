#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <windows.h>
#include <ole2.h>
#include <shlobj.h>
#include <shobjidl.h>

#include <memory>

#include "flutter_window.h"
#include "utils.h"

namespace {
enum class InstanceResult { acquired, activated, failed };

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

// path_provider_windows derives the preferences directory from ProductName.
bool AdoptPreviousSettings() {
  PWSTR base = nullptr;
  const HRESULT result =
      SHGetKnownFolderPath(FOLDERID_RoamingAppData, 0, nullptr, &base);
  if (FAILED(result)) return false;
  const std::wstring parent = std::wstring(base) + L"\\app.ekdys\\";
  CoTaskMemFree(base);
  const auto current = parent + L"Ekdys";
  const auto previous = parent + L"ekdys_client";
  auto has_current_directory = [&current]() {
    const DWORD value = GetFileAttributesW(current.c_str());
    return value != INVALID_FILE_ATTRIBUTES && (value & FILE_ATTRIBUTE_DIRECTORY) &&
           !(value & FILE_ATTRIBUTE_REPARSE_POINT);
  };
  if (has_current_directory()) return true;
  const DWORD attributes = GetFileAttributesW(previous.c_str());
  if (attributes == INVALID_FILE_ATTRIBUTES) {
    const DWORD error = GetLastError();
    return error == ERROR_FILE_NOT_FOUND || error == ERROR_PATH_NOT_FOUND;
  }
  if (!(attributes & FILE_ATTRIBUTE_DIRECTORY) ||
      (attributes & FILE_ATTRIBUTE_REPARSE_POINT)) return false;
  // Same parent and no replace flag: concurrent launches cannot overwrite data.
  return MoveFileExW(previous.c_str(), current.c_str(), MOVEFILE_WRITE_THROUGH) ||
         has_current_directory();
}

int RunClient() {
  // Attach to console when present (e.g., 'flutter run') or create a
  // new console when running with a debugger.
  if (!::AttachConsole(ATTACH_PARENT_PROCESS) && ::IsDebuggerPresent()) {
    CreateAndAttachConsole();
  }

  // Initialize COM, so that it is available for use in the library and/or
  // plugins.
  if (FAILED(OleInitialize(nullptr))) return EXIT_FAILURE;

  if (!AdoptPreviousSettings()) {
    MessageBoxW(nullptr, L"Ekdys could not open your existing settings. Check the permissions of your application data folder and try again.",
                L"Ekdys", MB_OK | MB_ICONERROR);
    OleUninitialize();
    return EXIT_FAILURE;
  }

  SetCurrentProcessExplicitAppUserModelID(L"com.benfach.ekdys.client");

  flutter::DartProject project(L"data");

  std::vector<std::string> command_line_arguments =
      GetCommandLineArguments();

  project.set_dart_entrypoint_arguments(std::move(command_line_arguments));

  FlutterWindow window(project);
  if (!window.Create(L"Ekdys", {1280, 720})) {
    window.Destroy();
    OleUninitialize();
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  BOOL message_status;
  while ((message_status = ::GetMessage(&msg, nullptr, 0, 0)) > 0) {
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
  const int result = RunClient();
  ReleaseMutex(mutex.get());
  return result;
}
