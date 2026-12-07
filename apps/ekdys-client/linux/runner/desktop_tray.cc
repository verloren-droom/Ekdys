#include "desktop_tray.h"

#ifdef EKDYS_APPINDICATOR
#ifdef EKDYS_AYATANA
#include <libayatana-appindicator/app-indicator.h>
#else
#include <libappindicator/app-indicator.h>
#endif
#endif

#include <algorithm>
#include <cstring>
#include <map>
#include <set>
#include <string>
#include <string>
#include <utility>
#include <vector>

namespace {
constexpr const char* kActions[] = {"plugins", "settings", "account", "quit"};
constexpr size_t kActionCount = sizeof(kActions) / sizeof(kActions[0]);
}  // namespace

struct DesktopTray::Impl {
  GtkWindow* window;
  FlMethodChannel* channel;
  const std::string logo;
#ifdef EKDYS_APPINDICATOR
  AppIndicator* indicator = nullptr;
  GtkWidget* menu = nullptr;
  bool connected = false;
  bool closed_to_tray = false;
  gulong close_handler = 0;
#endif

  Impl(GtkWindow* owner, FlBinaryMessenger* messenger, const gchar* icon)
      : window(owner), logo(icon) {
    g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
    channel = fl_method_channel_new(messenger, "app.ekdys/desktop",
                                    FL_METHOD_CODEC(codec));
    fl_method_channel_set_method_call_handler(
        channel,
        [](FlMethodChannel*, FlMethodCall* call, gpointer data) {
          static_cast<Impl*>(data)->Handle(call);
        },
        this, nullptr);
#ifdef EKDYS_APPINDICATOR
    g_object_add_weak_pointer(G_OBJECT(window),
                              reinterpret_cast<gpointer*>(&window));
    close_handler = g_signal_connect(
        window, "delete-event",
        G_CALLBACK(+[](GtkWidget* widget, GdkEvent*, gpointer data) -> gboolean {
          auto* self = static_cast<Impl*>(data);
          if (!self->connected || !self->menu) return FALSE;
          self->closed_to_tray = true;
          gtk_widget_hide(widget);
          return TRUE;
        }),
        this);
#endif
  }

  ~Impl() {
    fl_method_channel_set_method_call_handler(channel, nullptr, nullptr,
                                              nullptr);
#ifdef EKDYS_APPINDICATOR
    if (window) {
      g_signal_handler_disconnect(window, close_handler);
      g_object_remove_weak_pointer(G_OBJECT(window),
                                   reinterpret_cast<gpointer*>(&window));
    }
#endif
    Remove();
    g_object_unref(channel);
  }

  void Remove() {
#ifdef EKDYS_APPINDICATOR
    if (indicator) {
      g_signal_handlers_disconnect_by_data(indicator, this);
      app_indicator_set_status(indicator, APP_INDICATOR_STATUS_PASSIVE);
    }
    g_clear_object(&indicator);
    connected = false;
    if (menu) {
      gtk_widget_destroy(menu);
      g_object_unref(menu);
      menu = nullptr;
    }
#endif
  }

  void Action(const char* action) {
    g_autoptr(FlValue) value = fl_value_new_string(action);
    fl_method_channel_invoke_method(channel, "action", value,
                                    nullptr, nullptr, nullptr);
  }

  void Handle(FlMethodCall* call) {
    const gchar* method = fl_method_call_get_name(call);
    FlValue* arguments = fl_method_call_get_args(call);
    if (strcmp(method, "configure") == 0) {
      const gchar* labels[kActionCount];
      if (!arguments || fl_value_get_type(arguments) != FL_VALUE_TYPE_MAP ||
          fl_value_get_length(arguments) != kActionCount + 6) {
        fl_method_call_respond_error(call, "invalid_tray_menu", nullptr,
                                     nullptr, nullptr);
        return;
      }
      for (size_t i = 0; i < kActionCount; ++i) {
        FlValue* value = fl_value_lookup_string(arguments, kActions[i]);
        if (!value || fl_value_get_type(value) != FL_VALUE_TYPE_STRING ||
            !*(labels[i] = fl_value_get_string(value)) ||
            strlen(labels[i]) > 512) {
          fl_method_call_respond_error(call, "invalid_tray_menu", nullptr,
                                       nullptr, nullptr);
          return;
        }
      }
      FlValue* group = fl_value_lookup_string(arguments, "pluginEntries");
      FlValue* account = fl_value_lookup_string(arguments, "accountAction");
      FlValue* account_action = fl_value_lookup_string(arguments, "accountActionId");
      FlValue* switch_account = fl_value_lookup_string(arguments, "switchAccount");
      if (!account || fl_value_get_type(account) != FL_VALUE_TYPE_STRING ||
          !*fl_value_get_string(account) || strlen(fl_value_get_string(account)) > 512 ||
          !account_action || fl_value_get_type(account_action) != FL_VALUE_TYPE_STRING ||
          !switch_account || fl_value_get_type(switch_account) != FL_VALUE_TYPE_STRING ||
          !*fl_value_get_string(switch_account) ||
          strlen(fl_value_get_string(switch_account)) > 512 ||
          (strcmp(fl_value_get_string(account_action), "signIn") != 0 &&
           strcmp(fl_value_get_string(account_action), "signOut") != 0)) {
        fl_method_call_respond_error(call, "invalid_tray_menu", nullptr, nullptr, nullptr);
        return;
      }
      FlValue* raw = fl_value_lookup_string(arguments, "entries");
      if (!group || fl_value_get_type(group) != FL_VALUE_TYPE_STRING ||
          !*fl_value_get_string(group) ||
          strlen(fl_value_get_string(group)) > 512 || !raw ||
          fl_value_get_type(raw) != FL_VALUE_TYPE_LIST ||
          fl_value_get_length(raw) > 20) {
        fl_method_call_respond_error(call, "invalid_tray_menu", nullptr,
                                     nullptr, nullptr);
        return;
      }
      std::vector<std::pair<std::string, std::string>> entries;
      std::set<std::string> ids;
      for (size_t i = 0; i < fl_value_get_length(raw); ++i) {
        FlValue* entry = fl_value_get_list_value(raw, i);
        if (fl_value_get_type(entry) != FL_VALUE_TYPE_MAP ||
            fl_value_get_length(entry) != 2) {
          fl_method_call_respond_error(call, "invalid_tray_menu", nullptr,
                                       nullptr, nullptr);
          return;
        }
        FlValue* id = fl_value_lookup_string(entry, "id");
        FlValue* label = fl_value_lookup_string(entry, "label");
        if (!id || !label || fl_value_get_type(id) != FL_VALUE_TYPE_STRING ||
            fl_value_get_type(label) != FL_VALUE_TYPE_STRING) {
          fl_method_call_respond_error(call, "invalid_tray_menu", nullptr,
                                       nullptr, nullptr);
          return;
        }
        std::string token = fl_value_get_string(id);
        const char* title = fl_value_get_string(label);
        if (token.size() < 7 || token.size() > 22 ||
            token.compare(0, 6, "entry:") != 0 ||
            !std::all_of(token.begin() + 6, token.end(),
                         [](char c) { return c >= '0' && c <= '9'; }) ||
            !ids.insert(token).second || !*title || strlen(title) > 128) {
          fl_method_call_respond_error(call, "invalid_tray_menu", nullptr,
                                       nullptr, nullptr);
          return;
        }
        entries.emplace_back(std::move(token), title);
      }
      FlValue* shortcuts = fl_value_lookup_string(arguments, "shortcuts");
      if (!shortcuts || fl_value_get_type(shortcuts) != FL_VALUE_TYPE_MAP ||
          fl_value_get_length(shortcuts) > 4) {
        fl_method_call_respond_error(call, "invalid_tray_menu", nullptr,
                                     nullptr, nullptr);
        return;
      }
      std::map<std::string, std::pair<guint, GdkModifierType>> hints;
      for (size_t i = 0; i < fl_value_get_length(shortcuts); ++i) {
        FlValue* field = fl_value_get_map_key(shortcuts, i);
        FlValue* values = fl_value_get_map_value(shortcuts, i);
        const gchar* action = fl_value_get_type(field) == FL_VALUE_TYPE_STRING
            ? fl_value_get_string(field) : "";
        if ((strcmp(action, "plugins") && strcmp(action, "settings") &&
             strcmp(action, "accountAction") && strcmp(action, "workspace")) ||
            fl_value_get_type(values) != FL_VALUE_TYPE_LIST ||
            fl_value_get_length(values) != 3) {
          fl_method_call_respond_error(call, "invalid_tray_menu", nullptr,
                                       nullptr, nullptr);
          return;
        }
        FlValue* key = fl_value_get_list_value(values, 0);
        FlValue* modifiers = fl_value_get_list_value(values, 1);
        guint keyval = GDK_KEY_VoidSymbol;
        if (fl_value_get_type(key) == FL_VALUE_TYPE_STRING) {
          const gchar* name = fl_value_get_string(key);
          const size_t length = strlen(name);
          if (length == 1 &&
              strchr("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789,./\\[]-=`", name[0])) {
            keyval = gdk_unicode_to_keyval(g_ascii_tolower(name[0]));
          } else if (length <= 3 && name[0] == 'F') {
            const guint function_key = gdk_keyval_from_name(name);
            if (function_key >= GDK_KEY_F1 && function_key <= GDK_KEY_F12)
              keyval = function_key;
          }
        }
        const int64_t flags = fl_value_get_type(modifiers) == FL_VALUE_TYPE_INT
            ? fl_value_get_int(modifiers) : -1;
        if (keyval == GDK_KEY_VoidSymbol || flags < 0 || flags > 15) {
          fl_method_call_respond_error(call, "invalid_tray_menu", nullptr,
                                       nullptr, nullptr);
          return;
        }
        const auto native = static_cast<GdkModifierType>(
            ((flags & 1) ? GDK_CONTROL_MASK : 0) | ((flags & 2) ? GDK_MOD1_MASK : 0) |
            ((flags & 4) ? GDK_SHIFT_MASK : 0) | ((flags & 8) ? GDK_SUPER_MASK : 0));
        hints.emplace(action, std::make_pair(keyval, native));
      }
      bool supported = false;
#ifdef EKDYS_APPINDICATOR
      if (!indicator) {
        indicator =
            app_indicator_new(APPLICATION_ID, logo.c_str(),
                              APP_INDICATOR_CATEGORY_APPLICATION_STATUS);
        app_indicator_set_title(indicator, "Ekdys");
        if (g_signal_lookup("activate", G_OBJECT_TYPE(indicator)) != 0) {
          g_signal_connect(
              indicator, "activate",
              G_CALLBACK(+[](AppIndicator*, gint, gint, gpointer data) {
                static_cast<Impl*>(data)->Action("show");
              }),
              this);
        }
        g_signal_connect(
            indicator, "connection-changed",
            G_CALLBACK(+[](AppIndicator*, gboolean connected, gpointer data) {
              auto* self = static_cast<Impl*>(data);
              self->connected = connected;
              if (!connected && self->closed_to_tray && self->window) {
                self->closed_to_tray = false;
                gtk_window_present(self->window);
              }
            }),
            this);
      }
      GtkWidget* next = gtk_menu_new();
      g_object_ref_sink(next);
      GtkAccelGroup* accelerators = gtk_accel_group_new();
      gtk_menu_set_accel_group(GTK_MENU(next), accelerators);
      g_object_unref(accelerators);  // The menu owns this group.
      auto append = [&](GtkWidget* parent, const char* title,
                        const char* action, const char* shortcut) {
        GtkWidget* item = gtk_menu_item_new_with_label(title);
        g_object_set_data_full(G_OBJECT(item), "ekdys-action", g_strdup(action),
                               g_free);
        g_signal_connect(
            item, "activate", G_CALLBACK(+[](GtkMenuItem* item, gpointer data) {
              auto* self = static_cast<Impl*>(data);
              const auto* action = static_cast<const char*>(
                  g_object_get_data(G_OBJECT(item), "ekdys-action"));
              self->Action(action);
            }),
            this);
        if (const auto hint = hints.find(shortcut); hint != hints.end()) {
          gtk_widget_add_accelerator(item, "activate", accelerators,
                                     hint->second.first, hint->second.second, GTK_ACCEL_VISIBLE);
        }
        gtk_menu_shell_append(GTK_MENU_SHELL(parent), item);
      };
      if (!entries.empty()) {
        GtkWidget* submenu = gtk_menu_new();
        for (const auto& entry : entries)
          append(submenu, entry.second.c_str(), entry.first.c_str(),
                 entries.size() == 1 ? "workspace" : "");
        GtkWidget* item =
            gtk_menu_item_new_with_label(fl_value_get_string(group));
        gtk_menu_item_set_submenu(GTK_MENU_ITEM(item), submenu);
        gtk_menu_shell_append(GTK_MENU_SHELL(next), item);
        gtk_menu_shell_append(GTK_MENU_SHELL(next),
                              gtk_separator_menu_item_new());
      }
      for (size_t i = 0; i < kActionCount; ++i) {
        if (i == kActionCount - 1)
          gtk_menu_shell_append(GTK_MENU_SHELL(next),
                                gtk_separator_menu_item_new());
        if (i == 2) {
          GtkWidget* submenu = gtk_menu_new();
          if (strcmp(fl_value_get_string(account_action), "signOut") == 0) {
            append(submenu, fl_value_get_string(switch_account), "switchAccount", "");
          }
          append(submenu, fl_value_get_string(account),
                 fl_value_get_string(account_action), "accountAction");
          GtkWidget* item = gtk_menu_item_new_with_label(labels[i]);
          gtk_menu_item_set_submenu(GTK_MENU_ITEM(item), submenu);
          gtk_menu_shell_append(GTK_MENU_SHELL(next), item);
        } else {
          append(next, labels[i], kActions[i], kActions[i]);
        }
      }
      gtk_widget_show_all(next);
      app_indicator_set_menu(indicator, GTK_MENU(next));
      if (menu) {
        gtk_widget_destroy(menu);
        g_object_unref(menu);
      }
      menu = next;
      app_indicator_set_status(indicator, APP_INDICATOR_STATUS_ACTIVE);
      supported = true;
#else
      (void)labels;
      (void)entries;
#endif
      g_autoptr(FlValue) result = fl_value_new_bool(supported);
      fl_method_call_respond_success(call, result, nullptr);
      return;
    }
    if (arguments && fl_value_get_type(arguments) != FL_VALUE_TYPE_NULL) {
      fl_method_call_respond_not_implemented(call, nullptr);
      return;
    }
    if (strcmp(method, "show") == 0) {
#ifdef EKDYS_APPINDICATOR
      closed_to_tray = false;
#endif
      gtk_window_deiconify(window);
      gtk_window_present(window);
    } else if (strcmp(method, "quit") == 0) {
      g_application_quit(G_APPLICATION(gtk_window_get_application(window)));
    } else if (strcmp(method, "dispose") == 0) {
      Remove();
    } else {
      fl_method_call_respond_not_implemented(call, nullptr);
      return;
    }
    fl_method_call_respond_success(call, nullptr, nullptr);
  }
};

DesktopTray::DesktopTray(GtkWindow* window, FlBinaryMessenger* messenger, const gchar* logo)
    : impl_(std::make_unique<Impl>(window, messenger, logo)) {}

DesktopTray::~DesktopTray() = default;
