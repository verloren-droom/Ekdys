#include "desktop_tray.h"

#include <flutter/standard_method_codec.h>
#include <shellapi.h>

#include <algorithm>
#include <iterator>
#include <map>
#include <set>
#include <string_view>

#include "resource.h"
#include "utf8.h"
#include "win32_window.h"

namespace {
constexpr UINT kTrayMessage = WM_APP + 44;
constexpr UINT kTrayId = 1;
constexpr const char* kActions[] = {"plugins", "settings", "account", "quit"};
constexpr size_t kActionCount = std::size(kActions);
constexpr UINT kSwitchAccountCommand = kActionCount + 1;
constexpr UINT kFirstPluginCommand = kSwitchAccountCommand + 1;

const std::string* NotificationKind(const flutter::EncodableValue* value) {
  const auto* kind = value ? std::get_if<std::string>(value) : nullptr;
  if (kind && (*kind == "announcement" || *kind == "registration" || *kind == "avatarReview")) {
    return kind;
  }
  return nullptr;
}

template <size_t N>
bool CopyPrompt(const std::string& value, wchar_t (&target)[N]) {
  return !value.empty() && value.size() <= 512 &&
         value.find('\0') == std::string::npos &&
         MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value.c_str(), -1,
                             target, static_cast<int>(N)) != 0;
}

std::wstring WideLabel(const std::string& text) {
  if (text.empty() || text.size() > 512) return {};
  auto value = Utf16FromUtf8(text);
  // Win32 interprets ampersands as menu mnemonics; plugin titles are plain
  // text.
  for (size_t index = 0;
       (index = value.find(L'&', index)) != std::wstring::npos; index += 2) {
    value.insert(index, 1, L'&');
  }
  return value;
}

const std::string* TextField(const flutter::EncodableMap& map,
                             const char* key) {
  const auto entry = map.find(flutter::EncodableValue(key));
  return entry == map.end() ? nullptr
                            : std::get_if<std::string>(&entry->second);
}

HMENU AppendSubmenu(HMENU parent, const std::wstring& label) {
  HMENU submenu = CreatePopupMenu();
  if (!submenu) return nullptr;
  // DestroyMenu(parent) owns the submenu only after a successful insertion.
  if (AppendMenuW(parent, MF_POPUP, reinterpret_cast<UINT_PTR>(submenu),
                  label.c_str())) return submenu;
  DestroyMenu(submenu);
  return nullptr;
}
}  // namespace

DesktopTray::DesktopTray(HWND window, flutter::BinaryMessenger* messenger)
    : window_(window),
      taskbar_created_(RegisterWindowMessageW(L"TaskbarCreated")),
      channel_(
          std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
              messenger, "app.ekdys/desktop",
              &flutter::StandardMethodCodec::GetInstance())) {
  channel_->SetMethodCallHandler([this](const auto& call, auto result) {
    if (call.method_name() == "configure") {
      const auto* map =
          call.arguments()
              ? std::get_if<flutter::EncodableMap>(call.arguments())
              : nullptr;
      if (!map || map->size() != kActionCount + 7) {
        result->Error("invalid_tray_menu");
        return;
      }
      std::wstring labels[kActionCount];
      for (size_t i = 0; i < kActionCount; ++i) {
        const auto* label = TextField(*map, kActions[i]);
        if (!label || (labels[i] = WideLabel(*label)).empty()) {
          result->Error("invalid_tray_menu");
          return;
        }
      }
      const auto* group = TextField(*map, "pluginEntries");
      const auto* account = TextField(*map, "accountAction");
      const auto* account_action = TextField(*map, "accountActionId");
      const auto* switch_account = TextField(*map, "switchAccount");
      const auto* switch_action = TextField(*map, "switchAccountId");
      std::wstring account_label = account ? WideLabel(*account) : L"";
      std::wstring switch_account_label = switch_account ? WideLabel(*switch_account) : L"";
      if (account_label.empty() || switch_account_label.empty() ||
          !account_action || account_action->empty() || !switch_action) {
        result->Error("invalid_tray_menu");
        return;
      }
      const auto field = map->find(flutter::EncodableValue("entries"));
      const auto* raw =
          field == map->end()
              ? nullptr
              : std::get_if<flutter::EncodableList>(&field->second);
      std::wstring group_label = group ? WideLabel(*group) : L"";
      if (group_label.empty() || !raw || raw->size() > 20) {
        result->Error("invalid_tray_menu");
        return;
      }
      std::vector<std::pair<std::string, std::wstring>> entries;
      std::set<std::string> ids;
      for (const auto& value : *raw) {
        const auto* entry = std::get_if<flutter::EncodableMap>(&value);
        const auto* id = entry ? TextField(*entry, "id") : nullptr;
        const auto* label = entry ? TextField(*entry, "label") : nullptr;
        std::wstring title = label ? WideLabel(*label) : L"";
        if (!entry || entry->size() != 2 || !id || id->size() < 7 ||
            id->size() > 22 || id->compare(0, 6, "entry:") != 0 ||
            !std::all_of(id->begin() + 6, id->end(),
                         [](char c) { return c >= '0' && c <= '9'; }) ||
            !ids.insert(*id).second || !label || label->size() > 128 ||
            title.empty()) {
          result->Error("invalid_tray_menu");
          return;
        }
        entries.emplace_back(*id, std::move(title));
      }
      const auto shortcuts_field = map->find(flutter::EncodableValue("shortcuts"));
      const auto* shortcuts = shortcuts_field == map->end()
          ? nullptr : std::get_if<flutter::EncodableMap>(&shortcuts_field->second);
      if (!shortcuts || shortcuts->size() > 4) {
        result->Error("invalid_tray_menu");
        return;
      }
      std::map<std::string, std::wstring> hints;
      for (const auto& [action_key, value] : *shortcuts) {
        const auto* action = std::get_if<std::string>(&action_key);
        const auto* fields = std::get_if<flutter::EncodableList>(&value);
        if (!action || !fields || fields->size() != 3 ||
            (*action != "plugins" && *action != "settings" &&
             *action != "accountAction" && *action != "workspace")) {
          result->Error("invalid_tray_menu");
          return;
        }
        const auto* label = std::get_if<std::string>(&fields->at(2));
        if (!label || label->size() > 64 || label->find_first_of("\t\r\n") != std::string::npos ||
            (hints[*action] = WideLabel(*label)).empty()) {
          result->Error("invalid_tray_menu");
          return;
        }
      }
      auto append_hint = [&](std::wstring& title, const char* action) {
        const auto hint = hints.find(action);
        if (hint != hints.end()) title += L"\t" + hint->second;
      };
      append_hint(labels[0], "plugins");
      append_hint(labels[1], "settings");
      append_hint(account_label, "accountAction");
      if (entries.size() == 1) append_hint(entries.front().second, "workspace");
      for (size_t i = 0; i < kActionCount; ++i)
        labels_[i] = std::move(labels[i]);
      entries_label_ = std::move(group_label);
      account_label_ = std::move(account_label);
      switch_account_label_ = std::move(switch_account_label);
      account_action_ = *account_action;
      switch_account_action_ = *switch_action;
      entries_ = std::move(entries);
      ++menu_revision_;
      result->Success(flutter::EncodableValue(visible_ || AddIcon()));
      return;
    }
    if (call.arguments() && !call.arguments()->IsNull()) {
      result->NotImplemented();
      return;
    }
    if (call.method_name() == "show") {
      Win32Window::Activate(window_);
    } else if (call.method_name() == "quit") {
      if (!PostMessageW(window_, WM_CLOSE, 0, 0)) {
        result->Error("tray_quit_failed");
        return;
      }
      quit_requested_ = true;
    } else if (call.method_name() == "dispose") {
      RemoveIcon();
    } else {
      result->NotImplemented();
      return;
    }
    result->Success();
  });
}

DesktopTray::~DesktopTray() {
  channel_->SetMethodCallHandler(nullptr);
  RemoveIcon();
}

bool DesktopTray::AddIcon() {
  NOTIFYICONDATAW icon{};
  icon.cbSize = sizeof(icon);
  icon.hWnd = window_;
  icon.uID = kTrayId;
  icon.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
  icon.uCallbackMessage = kTrayMessage;
  icon.hIcon =
      LoadIconW(GetModuleHandle(nullptr), MAKEINTRESOURCEW(IDI_APP_ICON));
  wcscpy_s(icon.szTip, L"Ekdys");
  if (!Shell_NotifyIconW(NIM_ADD, &icon)) return false;
  // Only hide the window once the shell can send version 4 activation
  // events. Keep the menu so a later TaskbarCreated can register it again.
  icon.uVersion = NOTIFYICON_VERSION_4;
  if (!Shell_NotifyIconW(NIM_SETVERSION, &icon)) {
    Shell_NotifyIconW(NIM_DELETE, &icon);
    return false;
  }
  visible_ = true;
  return true;
}

bool DesktopTray::CanNotify() const {
  QUERY_USER_NOTIFICATION_STATE state{};
  return visible_ && !quit_requested_ &&
         SUCCEEDED(SHQueryUserNotificationState(&state)) &&
         state == QUNS_ACCEPTS_NOTIFICATIONS;
}

const char* DesktopTray::Notify(const std::string& title, const std::string& body,
                                const std::string& kind) {
  NOTIFYICONDATAW icon{};
  if (!CopyPrompt(title, icon.szInfoTitle) || !CopyPrompt(body, icon.szInfo)) return "failed";
  if (!CanNotify()) return "unavailable";
  icon.cbSize = sizeof(icon);
  icon.hWnd = window_;
  icon.uID = kTrayId;
  icon.uFlags = NIF_INFO | NIF_REALTIME;
  icon.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
  if (!Shell_NotifyIconW(NIM_MODIFY, &icon)) return "unknown";
  notification_kind_ = kind;
  return "ok";
}

bool DesktopTray::HandleNotification(const flutter::MethodCall<flutter::EncodableValue>& call,
                                     flutter::MethodResult<flutter::EncodableValue>& result) {
  using Value = flutter::EncodableValue;
  const auto& method = call.method_name();
  const auto* args = call.arguments();
  if (method == "notificationPermission") {
    result.Success(Value(args && std::holds_alternative<bool>(*args) && CanNotify()));
  } else if (method == "canPostClientNotification") {
    result.Success(Value(NotificationKind(args) && CanNotify()));
  } else if (method == "showClientNotification") {
    const auto* labels = args ? std::get_if<flutter::EncodableList>(args) : nullptr;
    if (!labels || labels->size() != 3) {
      result.Success(Value(false));
      return true;
    }
    const auto* kind = NotificationKind(&labels->front());
    const auto* title = std::get_if<std::string>(&(*labels)[1]);
    const auto* body = std::get_if<std::string>(&labels->back());
    result.Success(Value(kind && title && body &&
                         std::string_view(Notify(*title, *body, *kind)) == "ok"));
  } else if (method == "clearClientNotification") {
    const auto* kind = NotificationKind(args);
    if (visible_ && kind && notification_kind_ == *kind) {
      NOTIFYICONDATAW icon{};
      icon.cbSize = sizeof(icon);
      icon.hWnd = window_;
      icon.uID = kTrayId;
      icon.uFlags = NIF_INFO;
      if (Shell_NotifyIconW(NIM_MODIFY, &icon)) notification_kind_.clear();
    }
    result.Success();
  } else {
    return false;
  }
  return true;
}

void DesktopTray::RemoveIcon() {
  // A later TaskbarCreated must not bring back a disposed menu.
  labels_[0].clear();
  entries_.clear();
  if (!visible_) return;
  NOTIFYICONDATAW icon{};
  icon.cbSize = sizeof(icon);
  icon.hWnd = window_;
  icon.uID = kTrayId;
  Shell_NotifyIconW(NIM_DELETE, &icon);
  notification_kind_.clear();
  visible_ = false;
}

void DesktopTray::Action(const char* action) {
  channel_->InvokeMethod("action",
                         std::make_unique<flutter::EncodableValue>(action));
}

void DesktopTray::OpenMenu(POINT anchor) {
  HMENU menu = CreatePopupMenu();
  if (!menu) return;
  if (!entries_.empty()) {
    HMENU submenu = AppendSubmenu(menu, entries_label_);
    if (!submenu) {
      DestroyMenu(menu);
      return;
    }
    for (size_t i = 0; i < entries_.size(); ++i) {
      AppendMenuW(submenu, MF_STRING,
                  static_cast<UINT_PTR>(kFirstPluginCommand + i),
                  entries_[i].second.c_str());
    }
    AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
  }
  for (size_t i = 0; i < kActionCount; ++i) {
    if (i == kActionCount - 1) AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
    if (i == 2) {
      HMENU account = AppendSubmenu(menu, labels_[i]);
      if (!account) {
        DestroyMenu(menu);
        return;
      }
      if (!switch_account_action_.empty()) {
        AppendMenuW(account, MF_STRING, kSwitchAccountCommand, switch_account_label_.c_str());
      }
      AppendMenuW(account, MF_STRING, static_cast<UINT_PTR>(i + 1), account_label_.c_str());
      continue;
    }
    AppendMenuW(menu, MF_STRING, static_cast<UINT_PTR>(i + 1),
                labels_[i].c_str());
  }
  // The nested message loop can destroy the window, replace the menu, or
  // restart the shell. Do not keep the Flutter channel alive through teardown.
  const auto owner = weak_from_this();
  const auto revision = menu_revision_;
  const auto window = window_;
  SetForegroundWindow(window);
  const UINT command =
      TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                     anchor.x, anchor.y, 0, window, nullptr);
  DestroyMenu(menu);
  const auto tray = owner.lock();
  if (!tray) return;
  PostMessageW(window, WM_NULL, 0, 0);
  if (!tray->visible_ || tray->quit_requested_ || tray->menu_revision_ != revision) return;
  if (command == 3)
    tray->Action(tray->account_action_.c_str());
  else if (command == kSwitchAccountCommand && !tray->switch_account_action_.empty())
    tray->Action(tray->switch_account_action_.c_str());
  else if (command >= 1 && command <= kActionCount)
    tray->Action(kActions[command - 1]);
  else if (command >= kFirstPluginCommand && command - kFirstPluginCommand < tray->entries_.size()) {
    tray->Action(tray->entries_[command - kFirstPluginCommand].first.c_str());
  }
}

bool DesktopTray::HandleMessage(UINT message, WPARAM wparam, LPARAM lparam) {
  if (taskbar_created_ && message == taskbar_created_ && !quit_requested_ &&
      !labels_[0].empty()) {
    ++menu_revision_;
    visible_ = false;
    notification_kind_.clear();
    if (!AddIcon() && !IsWindowVisible(window_)) ShowWindow(window_, SW_SHOW);
    channel_->InvokeMethod("trayAvailabilityChanged",
                           std::make_unique<flutter::EncodableValue>(visible_));
    return true;
  }
  if (message == WM_CLOSE && visible_ && !quit_requested_) {
    ShowWindow(window_, SW_HIDE);
    return true;
  }
  if (message != kTrayMessage || HIWORD(lparam) != kTrayId ||
      !visible_ || quit_requested_) return false;
  // The shell reports both mouse messages and semantic activation events.
  // Use the latter for both keyboard and mouse input.
  switch (LOWORD(lparam)) {
    case NIN_SELECT:
    case NIN_KEYSELECT:
    case NIN_BALLOONUSERCLICK:
      Action("show");
      break;
    case WM_CONTEXTMENU:
      OpenMenu({static_cast<short>(LOWORD(wparam)), static_cast<short>(HIWORD(wparam))});
      break;
  }
  return true;
}
