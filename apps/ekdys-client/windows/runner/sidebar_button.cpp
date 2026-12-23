#include "sidebar_button.h"

#include <commctrl.h>
#include <dwmapi.h>
#include <uxtheme.h>
#include <windowsx.h>

#include "sidebar_icon.h"
#include "utf8.h"

namespace {
using Value = flutter::EncodableValue;
using Channel = flutter::MethodChannel<Value>;

template <typename T>
const T* Field(const flutter::EncodableMap& args, const char* name) {
  const auto it = args.find(Value(name));
  return it == args.end() ? nullptr : std::get_if<T>(&it->second);
}

int FrameStroke(HWND window) {
  // Windows 11 reports the actual painted border. Older systems expose the
  // per-DPI border metric, which excludes the invisible resize padding.
  constexpr DWORD kVisibleFrameBorderThickness = 37;
  UINT stroke = 0;
  if (SUCCEEDED(DwmGetWindowAttribute(window, kVisibleFrameBorderThickness,
                                      &stroke, sizeof(stroke))) && stroke > 0) {
    return static_cast<int>(stroke);
  }
  return GetSystemMetricsForDpi(SM_CYBORDER, GetDpiForWindow(window));
}

double IconOpacity(UINT state) {
  if (state & (ODS_DISABLED | ODS_SELECTED)) return 1;
  HIGHCONTRASTW contrast{sizeof(contrast), 0, nullptr};
  if (SystemParametersInfoW(SPI_GETHIGHCONTRAST, sizeof(contrast), &contrast, 0) &&
      (contrast.dwFlags & HCF_HIGHCONTRASTON)) return 1;
  return 0.72;
}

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
  } else if (message == WM_DPICHANGED_AFTERPARENT || message == WM_SYSCOLORCHANGE ||
             message == WM_SETTINGCHANGE) {
    InvalidateRect(button, nullptr, FALSE);
  } else if (message == WM_NCDESTROY) {
    RemoveWindowSubclass(button, ButtonProc, id);
  }
  return DefSubclassProc(button, message, wparam, lparam);
}
}  // namespace

SidebarButton::SidebarButton(HWND window, HWND content, flutter::BinaryMessenger* messenger)
    : window_(window),
      content_(content),
      button_(CreateWindowExW(0, L"BUTTON", L"", WS_CHILD | BS_OWNERDRAW,
                              0, 0, 0, 0, window, nullptr, GetModuleHandleW(nullptr), nullptr)),
      channel_(messenger, "app.ekdys/sidebar", &flutter::StandardMethodCodec::GetInstance()) {
  if (!button_) return;
  if (!SetWindowSubclass(button_, ButtonProc, 1, reinterpret_cast<DWORD_PTR>(&channel_)) ||
      FAILED(BufferedPaintInit())) {
    DestroyWindow(button_);
    button_ = nullptr;
    return;
  }
  channel_.SetMethodCallHandler([this](const auto& call, auto result) {
    if (call.method_name() != "update") {
      result->NotImplemented();
      return;
    }
    const auto* value = call.arguments();
    if (!value || value->IsNull()) {
      SetVisible(false);
      result->Success();
      return;
    }
    const auto* args = std::get_if<flutter::EncodableMap>(value);
    const auto* label = args ? Field<std::string>(*args, "label") : nullptr;
    const auto* hidden = args ? Field<bool>(*args, "hidden") : nullptr;
    const auto* enabled = args ? Field<bool>(*args, "enabled") : nullptr;
    if (!label || !hidden || !enabled) {
      result->Error("sidebar_invalid");
      return;
    }
    collapsed_ = *hidden;
    EnableWindow(button_, *enabled);
    if (!SetWindowTextW(button_, Utf16FromUtf8(*label).c_str()) || !SetVisible(true)) {
      SetVisible(false);
      result->Error("sidebar_unavailable");
      return;
    }
    InvalidateRect(button_, nullptr, FALSE);
    result->Success();
  });
}

SidebarButton::~SidebarButton() {
  if (!button_) return;
  channel_.SetMethodCallHandler(nullptr);
  if (IsWindow(button_)) DestroyWindow(button_);
  BufferedPaintUnInit();
}

bool SidebarButton::SetVisible(bool visible) {
  if (visible_ == visible) return true;
  visible_ = visible;
  if (!visible) {
    ShowWindow(button_, SW_HIDE);
    button_bounds_ = {};
    const MARGINS margins{};
    DwmExtendFrameIntoClientArea(window_, &margins);
  }
  // Recalculate the client area before placing either child window.
  if (!SetWindowPos(window_, nullptr, 0, 0, 0, 0,
                    SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE)) {
    return false;
  }
  return !visible || Layout();
}

bool SidebarButton::Layout() {
  // Only inset the opaque child. Leaving a strip in WM_NCCALCSIZE would
  // squeeze the system caption buttons back into that strip.
  const bool maximized = IsZoomed(window_) != FALSE;
  const int inset = maximized ? 0 : FrameStroke(window_);
  const int top = maximized ? border_ : inset;
  const RECT bounds{inset, top, height_ * 3 / 2 - inset, height_ - inset};
  if (IsRectEmpty(&bounds)) return false;
  if (EqualRect(&bounds, &button_bounds_)) return true;
  const MARGINS margins{0, 0, height_, 0};
  if (FAILED(DwmExtendFrameIntoClientArea(window_, &margins)) ||
      !SetWindowPos(button_, HWND_TOP, bounds.left, bounds.top, bounds.right - bounds.left,
                    bounds.bottom - bounds.top, SWP_NOACTIVATE | SWP_SHOWWINDOW)) {
    return false;
  }
  // The main window may still be waiting for its first Flutter frame.
  // Check the child's own visibility, independent of the parent's state.
  if (!(GetWindowLongPtrW(button_, GWL_STYLE) & WS_VISIBLE)) return false;
  button_bounds_ = bounds;
  // Windows may copy the old pixels when the child is resized or moved.
  InvalidateRect(button_, nullptr, FALSE);
  return true;
}

void SidebarButton::Draw(const DRAWITEMSTRUCT& item) const {
  const int width = item.rcItem.right - item.rcItem.left;
  const int height = item.rcItem.bottom - item.rcItem.top;
  const double scale = GetDpiForWindow(window_) / static_cast<double>(USER_DEFAULT_SCREEN_DPI);
  const auto foreground = GetSysColor(
      (item.itemState & ODS_DISABLED) ? COLOR_GRAYTEXT : COLOR_BTNTEXT);
  const int background = (item.itemState & ODS_SELECTED) ? COLOR_BTNFACE : COLOR_WINDOW;
  const auto surface = GetSysColor(background);
  const double opacity = IconOpacity(item.itemState);

  HDC dc = nullptr;
  BP_PAINTPARAMS params{sizeof(params), BPPF_NOCLIP, nullptr, nullptr};
  const auto paint = BeginBufferedPaint(item.hDC, &item.rcItem, BPBF_TOPDOWNDIB, &params, &dc);
  if (!paint) dc = item.hDC;
  RGBQUAD* pixels = nullptr;
  int stride = 0;
  if (paint) GetBufferedPaintBits(paint, &pixels, &stride);
  if (!pixels) FillRect(dc, &item.rcItem, GetSysColorBrush(background));
  for (int y = 0; y < height; ++y) {
    for (int x = 0; x < width; ++x) {
      const double alpha = opacity * SidebarIconCoverage(
          x + 0.5 - width * 0.5, y + 0.5 - height * 0.5, scale, collapsed_);
      const auto blend = [alpha](BYTE bg, BYTE fg) {
        return static_cast<BYTE>(bg + (fg - bg) * alpha + 0.5);
      };
      const BYTE r = blend(GetRValue(surface), GetRValue(foreground));
      const BYTE g = blend(GetGValue(surface), GetGValue(foreground));
      const BYTE b = blend(GetBValue(surface), GetBValue(foreground));
      if (pixels) {
        pixels[y * stride + x] = {b, g, r, 255};
      } else if (alpha > 0) {
        SetPixelV(dc, item.rcItem.left + x, item.rcItem.top + y, RGB(r, g, b));
      }
    }
  }
  if (item.itemState & ODS_FOCUS) DrawFocusRect(dc, &item.rcItem);
  if (paint) {
    if (!pixels || (item.itemState & ODS_FOCUS)) BufferedPaintSetAlpha(paint, nullptr, 255);
    EndBufferedPaint(paint, TRUE);
  }
}

std::optional<LRESULT> SidebarButton::HitTest(LPARAM lparam) const {
  POINT point{GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
  RECT client{};
  if (!ScreenToClient(window_, &point) || !GetClientRect(window_, &client)) return std::nullopt;
  const bool in_caption = point.y >= 0 && point.y < height_;
  const bool resizable = in_caption && !IsZoomed(window_);
  // DWM's close-button hit area may include the outer frame. Give the
  // visible outline and the side resize strips to the window first.
  if (resizable) {
    if (point.x < 0) return point.y < border_ ? HTTOPLEFT : HTLEFT;
    if (point.x >= client.right) return point.y < border_ ? HTTOPRIGHT : HTRIGHT;
  }
  LRESULT native = 0;
  if ((!resizable || point.y >= button_bounds_.top) &&
      DwmDefWindowProc(window_, WM_NCHITTEST, 0, lparam, &native)) {
    return native;
  }
  if (!in_caption || !PtInRect(&client, point)) return std::nullopt;
  if (resizable && point.y < border_) {
    if (point.x < border_) return HTTOPLEFT;
    if (point.x >= client.right - border_) return HTTOPRIGHT;
    return HTTOP;
  }
  return PtInRect(&button_bounds_, point) ? HTCLIENT : HTCAPTION;
}

std::optional<LRESULT> SidebarButton::HandleMessage(UINT message, WPARAM wparam, LPARAM lparam) {
  if (!visible_) return std::nullopt;
  if (message == WM_NCHITTEST) return HitTest(lparam);
  LRESULT result = 0;
  if (DwmDefWindowProc(window_, message, wparam, lparam, &result)) return result;
  switch (message) {
    case WM_NCCALCSIZE:
      if (wparam) {
        // A remaining top non-client strip makes DWM center the caption buttons
        // in that strip. Keep the other three native borders and reclaim the
        // entire top inset, including the resize border above the caption.
        auto& client = reinterpret_cast<NCCALCSIZE_PARAMS*>(lparam)->rgrc[0];
        const RECT outer = client;
        DefWindowProcW(window_, message, wparam, lparam);
        if (!IsIconic(window_)) {
          height_ = client.top - outer.top;
          border_ = outer.bottom - client.bottom;
        }
        client.top = outer.top;
        return 0;
      }
      break;
    case WM_DWMCOMPOSITIONCHANGED:
    case WM_SIZE:
      if (!IsIconic(window_) && !IsRectEmpty(&button_bounds_)) {
        if (message == WM_DWMCOMPOSITIONCHANGED) button_bounds_ = {};
        if (!Layout()) {
          SetVisible(false);
          channel_.InvokeMethod("unavailable", nullptr);
        }
      }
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
        if (GetFocus() == button_) SetFocus(content_);
        channel_.InvokeMethod("toggle", nullptr);
        return 0;
      }
      break;
  }
  return std::nullopt;
}
