#include "win32_window.h"

#include <dwmapi.h>
#include <flutter_windows.h>

#include <algorithm>
#include <optional>

#include "resource.h"

namespace {

/// Window attribute that enables dark mode window decorations.
///
/// Redefined in case the developer's machine has a Windows SDK older than
/// version 10.0.22000.0.
/// See: https://docs.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute
#ifndef DWMWA_USE_IMMERSIVE_DARK_MODE
#define DWMWA_USE_IMMERSIVE_DARK_MODE 20
#endif

constexpr const wchar_t kWindowClassName[] = L"EKDYS_MAIN_WINDOW";
constexpr const wchar_t kPreviewClassName[] = L"EKDYS_PREVIEW_WINDOW";
constexpr const wchar_t kWorkspaceClassName[] = L"EKDYS_WORKSPACE_WINDOW";
constexpr UINT kActivateMessage = WM_APP + 45;
constexpr DWORD kWindowStyle = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
constexpr Win32Window::Size kMinimumContentSize{800, 520};

/// Registry key for app theme preference.
///
/// A value of 0 indicates apps should use dark mode. A non-zero or missing
/// value indicates apps should use light mode.
constexpr const wchar_t kGetPreferredBrightnessRegKey[] =
  L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
constexpr const wchar_t kGetPreferredBrightnessRegValue[] = L"AppsUseLightTheme";

using EnableNonClientDpiScaling = BOOL __stdcall(HWND hwnd);

SIZE FrameSize(Win32Window::Size content, DWORD style, DWORD extended_style,
               UINT dpi) {
  RECT frame{0, 0, MulDiv(content.width, dpi, USER_DEFAULT_SCREEN_DPI),
             MulDiv(content.height, dpi, USER_DEFAULT_SCREEN_DPI)};
  AdjustWindowRectExForDpi(&frame, style, FALSE, extended_style, dpi);
  return {frame.right - frame.left, frame.bottom - frame.top};
}

std::optional<RECT> WorkArea(HMONITOR monitor) {
  MONITORINFO information{};
  information.cbSize = sizeof(information);
  if (!GetMonitorInfoW(monitor, &information)) return std::nullopt;
  const RECT& work = information.rcWork;
  if (work.right <= work.left || work.bottom <= work.top) return std::nullopt;
  return work;
}

RECT FitToWorkArea(RECT bounds, const RECT& work) {
  const LONG width = std::clamp(bounds.right - bounds.left, 1L,
                                work.right - work.left);
  const LONG height = std::clamp(bounds.bottom - bounds.top, 1L,
                                 work.bottom - work.top);
  const LONG left = std::clamp(bounds.left, work.left, work.right - width);
  const LONG top = std::clamp(bounds.top, work.top, work.bottom - height);
  return {left, top, left + width, top + height};
}

// Dynamically loads the |EnableNonClientDpiScaling| from the User32 module.
// This API is only needed for PerMonitor V1 awareness mode.
void EnableFullDpiSupportIfAvailable(HWND hwnd) {
  HMODULE user32_module = LoadLibraryA("User32.dll");
  if (!user32_module) {
    return;
  }
  auto enable_non_client_dpi_scaling =
      reinterpret_cast<EnableNonClientDpiScaling*>(
          GetProcAddress(user32_module, "EnableNonClientDpiScaling"));
  if (enable_non_client_dpi_scaling != nullptr) {
    enable_non_client_dpi_scaling(hwnd);
  }
  FreeLibrary(user32_module);
}

}  // namespace

const wchar_t* Win32Window::WindowClass() const {
  const auto* name = role_ == Role::main ? kWindowClassName
                     : role_ == Role::preview ? kPreviewClassName
                                              : kWorkspaceClassName;
  WNDCLASSW info{};
  const auto instance = GetModuleHandleW(nullptr);
  if (GetClassInfoW(instance, name, &info)) return name;
  info.hCursor = LoadCursorW(nullptr, IDC_ARROW);
  info.lpszClassName = name;
  info.style = CS_HREDRAW | CS_VREDRAW;
  info.hInstance = instance;
  info.hIcon = LoadIconW(instance, MAKEINTRESOURCEW(IDI_APP_ICON));
  info.lpfnWndProc = WndProc;
  return RegisterClassW(&info) ? name : nullptr;
}

Win32Window::~Win32Window() {
  Destroy();
}

bool Win32Window::Create(const std::wstring& title, Size size) {
  Destroy();

  const auto* window_class = WindowClass();
  if (!window_class) return false;

  const HWND foreground = GetForegroundWindow();
  const HMONITOR monitor = foreground
      ? MonitorFromWindow(foreground, MONITOR_DEFAULTTOPRIMARY)
      : MonitorFromPoint({0, 0}, MONITOR_DEFAULTTOPRIMARY);
  const UINT dpi = FlutterDesktopGetDpiForMonitor(monitor);
  SIZE frame = FrameSize(size, kWindowStyle, 0,
                         dpi ? dpi : USER_DEFAULT_SCREEN_DPI);
  int x = CW_USEDEFAULT;
  int y = CW_USEDEFAULT;
  if (const auto work = WorkArea(monitor)) {
    const LONG left = work->left + (work->right - work->left - frame.cx) / 2;
    const LONG top = work->top + (work->bottom - work->top - frame.cy) / 2;
    const RECT bounds =
        FitToWorkArea({left, top, left + frame.cx, top + frame.cy}, *work);
    x = bounds.left;
    y = bounds.top;
    frame = {bounds.right - bounds.left, bounds.bottom - bounds.top};
  }

  HWND window = CreateWindow(
      window_class, title.c_str(), kWindowStyle, x, y, frame.cx, frame.cy,
      nullptr, nullptr, GetModuleHandle(nullptr), this);

  if (!window) {
    return false;
  }

  UpdateTheme(window);

  return OnCreate();
}

bool Win32Window::Show() {
  shown_ = true;
  return ShowWindow(window_handle_, SW_SHOWNORMAL);
}

void Win32Window::Activate(HWND window) {
  ShowWindow(window, IsIconic(window) ? SW_RESTORE : SW_SHOW);
  SetForegroundWindow(window);
}

bool Win32Window::RequestActivation() {
  const HWND window = FindWindowW(kWindowClassName, nullptr);
  DWORD process = 0;
  if (!window || !GetWindowThreadProcessId(window, &process)) return false;
  AllowSetForegroundWindow(process);
  return PostMessageW(window, kActivateMessage, 0, 0) != FALSE;
}

// static
LRESULT CALLBACK Win32Window::WndProc(HWND const window,
                                      UINT const message,
                                      WPARAM const wparam,
                                      LPARAM const lparam) noexcept {
  if (message == WM_NCCREATE) {
    auto window_struct = reinterpret_cast<CREATESTRUCT*>(lparam);
    SetWindowLongPtr(window, GWLP_USERDATA,
                     reinterpret_cast<LONG_PTR>(window_struct->lpCreateParams));

    auto that = static_cast<Win32Window*>(window_struct->lpCreateParams);
    EnableFullDpiSupportIfAvailable(window);
    that->window_handle_ = window;
  } else if (Win32Window* that = GetThisFromHandle(window)) {
    return that->MessageHandler(window, message, wparam, lparam);
  }

  return DefWindowProc(window, message, wparam, lparam);
}

LRESULT
Win32Window::MessageHandler(HWND hwnd,
                            UINT const message,
                            WPARAM const wparam,
                            LPARAM const lparam) noexcept {
  LRESULT handled = 0;
  if (controller_ && message != WM_GETMINMAXINFO &&
      FlutterDesktopViewControllerHandleTopLevelWindowProc(
          controller_.get(), hwnd, message, wparam, lparam, &handled) &&
      message != WM_DESTROY) {
    return handled;
  }
  switch (message) {
    case kActivateMessage:
      // The first Flutter frame already shows the window on a cold start.
      if (shown_) Activate(hwnd);
      return 0;
    case WM_DESTROY:
      SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
      shown_ = false;
      OnDestroy();
      child_content_ = nullptr;
      controller_.reset();
      window_handle_ = nullptr;
      if (quit_on_close_) {
        PostQuitMessage(0);
      }
      return 0;

    case WM_GETMINMAXINFO: {
      const LRESULT result = DefWindowProc(hwnd, message, wparam, lparam);
      const UINT dpi = GetDpiForWindow(hwnd);
      if (!dpi) return result;
      const SIZE minimum = FrameSize(
          role_ == Role::main ? kMinimumContentSize : Size{320, 230},
          static_cast<DWORD>(GetWindowLongPtrW(hwnd, GWL_STYLE)),
          static_cast<DWORD>(GetWindowLongPtrW(hwnd, GWL_EXSTYLE)), dpi);
      auto& track = reinterpret_cast<MINMAXINFO*>(lparam)->ptMinTrackSize;
      track.x = std::max(track.x, minimum.cx);
      track.y = std::max(track.y, minimum.cy);
      if (const auto work =
              WorkArea(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))) {
        track.x = std::min(track.x, work->right - work->left);
        track.y = std::min(track.y, work->bottom - work->top);
      }
      return result;
    }

    case WM_DPICHANGED: {
      RECT bounds = *reinterpret_cast<const RECT*>(lparam);
      if (!IsZoomed(hwnd) && !IsIconic(hwnd)) {
        if (const auto work =
                WorkArea(MonitorFromRect(&bounds, MONITOR_DEFAULTTONEAREST))) {
          bounds = FitToWorkArea(bounds, *work);
        }
      }
      SetWindowPos(hwnd, nullptr, bounds.left, bounds.top,
                   bounds.right - bounds.left, bounds.bottom - bounds.top,
                   SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
      return 0;
    }
    case WM_SIZE: {
      RECT rect = GetClientArea();
      if (child_content_ != nullptr) {
        // Size and position the child window.
        MoveWindow(child_content_, rect.left, rect.top, rect.right - rect.left,
                   rect.bottom - rect.top, TRUE);
      }
      return 0;
    }

    case WM_ACTIVATE:
      if (LOWORD(wparam) != WA_INACTIVE && child_content_ != nullptr) {
        SetFocus(child_content_);
      }
      return 0;

    case WM_DWMCOLORIZATIONCOLORCHANGED:
      UpdateTheme(hwnd);
      return 0;
  }

  return DefWindowProc(window_handle_, message, wparam, lparam);
}

void Win32Window::Destroy() {
  if (window_handle_) DestroyWindow(window_handle_);
}

Win32Window* Win32Window::GetThisFromHandle(HWND const window) noexcept {
  return reinterpret_cast<Win32Window*>(
      GetWindowLongPtr(window, GWLP_USERDATA));
}

bool Win32Window::AttachView(FlutterDesktopViewControllerRef controller) {
  if (!controller) return false;
  controller_.reset(controller);
  const HWND content = FlutterDesktopViewGetHWND(FlutterDesktopViewControllerGetView(controller));
  if (!content) return false;
  SetParent(content, window_handle_);
  if (GetParent(content) != window_handle_) return false;
  child_content_ = content;
  RECT frame = GetClientArea();

  MoveWindow(content, frame.left, frame.top, frame.right - frame.left,
             frame.bottom - frame.top, true);

  SetFocus(child_content_);
  if (role_ != Role::workspace) {
    FlutterDesktopEngineSetNextFrameCallback(
        Engine(), [](void* data) { static_cast<Win32Window*>(data)->Show(); }, this);
  }
  FlutterDesktopViewControllerForceRedraw(controller);
  return true;
}

RECT Win32Window::GetClientArea() {
  RECT frame;
  GetClientRect(window_handle_, &frame);
  frame.top = std::min<LONG>(frame.bottom, CaptionHeight());
  return frame;
}

HWND Win32Window::GetHandle() {
  return window_handle_;
}

void Win32Window::SetQuitOnClose(bool quit_on_close) {
  quit_on_close_ = quit_on_close;
}

bool Win32Window::OnCreate() {
  // No-op; provided for subclasses.
  return true;
}

void Win32Window::OnDestroy() {
  // No-op; provided for subclasses.
}

void Win32Window::UpdateTheme(HWND const window) {
  DWORD light_mode;
  DWORD light_mode_size = sizeof(light_mode);
  LSTATUS result = RegGetValue(HKEY_CURRENT_USER, kGetPreferredBrightnessRegKey,
                               kGetPreferredBrightnessRegValue,
                               RRF_RT_REG_DWORD, nullptr, &light_mode,
                               &light_mode_size);

  if (result == ERROR_SUCCESS) {
    BOOL enable_dark_mode = light_mode == 0;
    DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE,
                          &enable_dark_mode, sizeof(enable_dark_mode));
  }
}
