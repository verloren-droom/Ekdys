#include "sidebar_button.h"

#include <commctrl.h>
#include <dwmapi.h>
#include <windowsx.h>

#include <algorithm>

#include "utf8.h"

namespace {
using Value = flutter::EncodableValue;
using Channel = flutter::MethodChannel<Value>;

LRESULT CALLBACK ButtonProc(HWND button, UINT message, WPARAM wparam, LPARAM lparam,
                            UINT_PTR id, DWORD_PTR data) {
  auto* channel = reinterpret_cast<Channel*>(data);
  if (message == WM_MOUSEMOVE) {
    TRACKMOUSEEVENT track{sizeof(track), TME_QUERY, button, 0};
    TrackMouseEvent(&track);
    if (!(track.dwFlags & TME_LEAVE)) {
      track = {sizeof(track), TME_LEAVE, button, 0};
      if (TrackMouseEvent(&track)) channel->InvokeMethod("enter", nullptr);
    }
  } else if (message == WM_MOUSELEAVE) {
    channel->InvokeMethod("exit", nullptr);
  } else if (message == WM_NCDESTROY) {
    RemoveWindowSubclass(button, ButtonProc, id);
  }
  return DefSubclassProc(button, message, wparam, lparam);
}
}  // namespace

SidebarButton::SidebarButton(HWND window, flutter::BinaryMessenger* messenger)
    : window_(window),
      button_(CreateWindowExW(0, L"BUTTON", L"", WS_CHILD | BS_OWNERDRAW,
                              0, 0, 0, 0, window, nullptr, GetModuleHandleW(nullptr), nullptr)),
      channel_(messenger, "app.ekdys/sidebar", &flutter::StandardMethodCodec::GetInstance()) {
  if (!button_) return;
  SetWindowSubclass(button_, ButtonProc, 1, reinterpret_cast<DWORD_PTR>(&channel_));
  channel_.SetMethodCallHandler([this](const auto& call, auto result) {
    if (call.method_name() != "update") {
      result->NotImplemented();
      return;
    }
    const auto* args = call.arguments() ? std::get_if<flutter::EncodableMap>(call.arguments()) : nullptr;
    if (args) {
      const auto label = Utf16FromUtf8(std::get<std::string>(args->at(Value("label"))));
      SetWindowTextW(button_, label.c_str());
      collapsed_ = std::get<bool>(args->at(Value("hidden")));
      EnableWindow(button_, std::get<bool>(args->at(Value("enabled"))));
    }
    if (visible_ != (args != nullptr)) {
      visible_ = args != nullptr;
      SetWindowPos(window_, nullptr, 0, 0, 0, 0,
                   SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
      Layout();
      ShowWindow(button_, visible_ ? SW_SHOWNOACTIVATE : SW_HIDE);
    }
    InvalidateRect(button_, nullptr, TRUE);
    result->Success();
  });
}

SidebarButton::~SidebarButton() {
  channel_.SetMethodCallHandler(nullptr);
  if (IsWindow(button_)) DestroyWindow(button_);
}

int SidebarButton::Height() const {
  return visible_ ? GetSystemMetricsForDpi(SM_CYCAPTION, GetDpiForWindow(window_)) : 0;
}

void SidebarButton::Layout() {
  const int height = Height();
  const MARGINS margins{0, 0, height, 0};
  DwmExtendFrameIntoClientArea(window_, &margins);
  MoveWindow(button_, 0, 0, height * 3 / 2, height, TRUE);
}

void SidebarButton::Draw(const DRAWITEMSTRUCT& item) const {
  const int height = Height();
  const auto dc = item.hDC;
  const int saved = SaveDC(dc);
  const int weight = std::max(1, height / 14);
  const auto pen = CreatePen(PS_SOLID, weight, GetSysColor(
      (item.itemState & ODS_DISABLED) ? COLOR_GRAYTEXT : COLOR_BTNTEXT));
  FillRect(dc, &item.rcItem, GetSysColorBrush(COLOR_BTNFACE));
  SelectObject(dc, pen);
  SelectObject(dc, GetStockObject(NULL_BRUSH));
  const int x = height * 3 / 8;
  const int y = height / 5;
  const int line = x + (collapsed_ ? height / 6 : height / 4);
  const int inset = collapsed_ ? height / 7 : 0;
  RoundRect(dc, x, y, item.rcItem.right - x, height - y, y, y);
  MoveToEx(dc, line, y + inset, nullptr);
  LineTo(dc, line, height - y - inset);
  if (item.itemState & ODS_FOCUS) DrawFocusRect(dc, &item.rcItem);
  RestoreDC(dc, saved);
  DeleteObject(pen);
}

std::optional<LRESULT> SidebarButton::HandleMessage(UINT message, WPARAM wparam, LPARAM lparam) {
  if (!visible_) return std::nullopt;
  LRESULT result = 0;
  if (DwmDefWindowProc(window_, message, wparam, lparam, &result)) return result;
  switch (message) {
    case WM_NCCALCSIZE:
      if (wparam) {
        // Keep the system resize borders. Extend only into the caption.
        DefWindowProcW(window_, message, wparam, lparam);
        reinterpret_cast<NCCALCSIZE_PARAMS*>(lparam)->rgrc[0].top -= Height();
        return 0;
      }
      break;
    case WM_NCHITTEST: {
      POINT point{GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
      ScreenToClient(window_, &point);
      RECT client{};
      GetClientRect(window_, &client);
      if (PtInRect(&client, point) && point.y < Height()) {
        return point.x < Height() * 3 / 2 ? HTCLIENT : HTCAPTION;
      }
      break;
    }
    case WM_SIZE:
    case WM_DWMCOMPOSITIONCHANGED:
      Layout();
      break;
    case WM_ERASEBKGND: {
      RECT rect{};
      GetClientRect(window_, &rect);
      rect.bottom = Height();
      FillRect(reinterpret_cast<HDC>(wparam), &rect, static_cast<HBRUSH>(GetStockObject(BLACK_BRUSH)));
      return 1;
    }
    case WM_DRAWITEM: {
      const auto* item = reinterpret_cast<const DRAWITEMSTRUCT*>(lparam);
      if (item && item->hwndItem == button_) {
        Draw(*item);
        return TRUE;
      }
      break;
    }
    case WM_COMMAND:
      if (reinterpret_cast<HWND>(lparam) == button_ && HIWORD(wparam) == BN_CLICKED) {
        channel_.InvokeMethod("toggle", nullptr);
        return 0;
      }
      break;
  }
  return std::nullopt;
}
