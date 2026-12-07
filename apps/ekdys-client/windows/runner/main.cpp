#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <windows.h>
#include <ole2.h>
#include <shlobj.h>
#include <shobjidl.h>

#include "flutter_window.h"
#include "utils.h"

namespace {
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
}  // namespace

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                      _In_ wchar_t *command_line, _In_ int show_command) {
  const HANDLE instance_guard = CreateMutexW(nullptr, FALSE, L"Local\\app.ekdys.client");
  if (!instance_guard) return EXIT_FAILURE;
  if (GetLastError() == ERROR_ALREADY_EXISTS) {
    if (HWND window = FindWindowW(L"EKDYS_MAIN_WINDOW", nullptr)) {
      ShowWindow(window, IsIconic(window) ? SW_RESTORE : SW_SHOW);
      SetForegroundWindow(window);
    }
    CloseHandle(instance_guard);
    return EXIT_SUCCESS;
  }
  // The process owns the handle until exit, including while hidden in the tray.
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
  Win32Window::Point origin(10, 10);
  Win32Window::Size size(1280, 720);
  if (!window.Create(L"Ekdys", origin, size)) {
    OleUninitialize();
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  while (::GetMessage(&msg, nullptr, 0, 0)) {
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  OleUninitialize();
  return EXIT_SUCCESS;
}
