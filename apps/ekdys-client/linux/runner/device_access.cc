#include "device_access.h"

#include "client_notifications.h"

#include <cstring>
#include <memory>
#include <string>

namespace {
constexpr char kNotificationOperation[] = "client.notification.show";

GApplication* window_application(GtkWindow* window) {
  auto* app = window ? gtk_window_get_application(window) : nullptr;
  return app ? G_APPLICATION(app) : nullptr;
}

struct Read;

struct Clipboard {
  GWeakRef window;
  FlMethodCall* pending = nullptr;
  std::string request;
  gint64 expires = 0;
  guint timeout = 0;
  guint outstanding = 0;
  const Read* current = nullptr;

  explicit Clipboard(GtkWindow* owner) { g_weak_ref_init(&window, owner); }
  ~Clipboard() {
    if (timeout) g_source_remove(timeout);
    g_clear_object(&pending);
    g_weak_ref_clear(&window);
  }
  bool foreground() {
    g_autoptr(GObject) owner = G_OBJECT(g_weak_ref_get(&window));
    return owner && gtk_window_is_active(GTK_WINDOW(owner)) &&
           gtk_widget_get_visible(GTK_WIDGET(owner));
  }
};

using Owner = std::shared_ptr<Clipboard>;

void respond(FlMethodCall* call, const char* status, const char* text = nullptr) {
  g_autoptr(FlValue) result = fl_value_new_map();
  fl_value_set_string_take(result, "status", fl_value_new_string(status));
  if (text) fl_value_set_string_take(result, "text", fl_value_new_string(text));
  fl_method_call_respond_success(call, result, nullptr);
}

const char* string_value(FlValue* value) {
  return value && fl_value_get_type(value) == FL_VALUE_TYPE_STRING
             ? fl_value_get_string(value) : nullptr;
}

// GTK3 completes its clipboard callback even after a timeout or a cancellation.
// Keep only the small callback identity until then, independently of the window.
struct Read {
  std::weak_ptr<Clipboard> owner;
};

void finish(Clipboard& state, const char* status) {
  if (!state.pending) return;
  if (state.timeout) g_source_remove(state.timeout);
  state.timeout = 0;
  state.request.clear();
  state.current = nullptr;
  g_autoptr(FlMethodCall) call = g_steal_pointer(&state.pending);
  respond(call, status);
}

gboolean expired(gpointer data) {
  auto& state = *static_cast<Clipboard*>(data);
  state.timeout = 0;
  finish(state, "timeout");
  return G_SOURCE_REMOVE;
}

void focus_changed(GtkWindow* window, GParamSpec*, gpointer data) {
  auto& state = **static_cast<Owner*>(data);
  if (!state.foreground()) {
    finish(state, "cancelled");
    cancel_plugin_notification(window_application(window), nullptr);
  }
}

void received(GtkClipboard*, GtkSelectionData* selection, gpointer data) {
  std::unique_ptr<Read> callback(static_cast<Read*>(data));
  auto owner = callback->owner.lock();
  if (!owner) return;
  auto& state = *owner;
  --state.outstanding;
  if (!state.pending || state.current != callback.get()) return;
  if (state.timeout) g_source_remove(state.timeout);
  state.timeout = 0;
  state.request.clear();
  state.current = nullptr;
  g_autoptr(FlMethodCall) call = g_steal_pointer(&state.pending);
  if (!state.foreground()) { respond(call, "cancelled"); return; }
  if (g_get_monotonic_time() >= state.expires) { respond(call, "timeout"); return; }
  int bytes = gtk_selection_data_get_length(selection);
  auto* contents = gtk_selection_data_get_data(selection);
  if (bytes < 0 || bytes > 512 || gtk_selection_data_get_format(selection) != 8 ||
      gtk_selection_data_get_data_type(selection) != gtk_selection_data_get_target(selection) ||
      (bytes && (!contents || !g_utf8_validate(reinterpret_cast<const char*>(contents), bytes, nullptr)))) {
    respond(call, "unavailable");
    return;
  }
  const std::string text(bytes ? reinterpret_cast<const char*>(contents) : "", bytes);
  respond(call, "ok", text.c_str());
}

void handle(FlMethodChannel*, FlMethodCall* call, gpointer data) {
  auto& owner = *static_cast<Owner*>(data);
  auto& state = *owner;
  auto* args = fl_method_call_get_args(call);
  const char* method = fl_method_call_get_name(call);
  g_autoptr(GtkWindow) window = GTK_WINDOW(g_weak_ref_get(&state.window));
  auto* app = window_application(window);
  if (strcmp(method, "available") == 0) {
    const char* op = string_value(args);
    const bool available = op &&
        (!strcmp(op, "client.clipboard.read") ||
         !strcmp(op, "client.clipboard.write") ||
         (!strcmp(op, kNotificationOperation) && plugin_notification_available(app)));
    g_autoptr(FlValue) reply = fl_value_new_bool(available);
    fl_method_call_respond_success(call, reply, nullptr);
    return;
  }
  if (strcmp(method, "cancel") == 0) {
    const char* id = string_value(args);
    if (id && state.request == id && state.pending) {
      finish(state, "cancelled");
    }
    if (id) cancel_plugin_notification(app, id);
    fl_method_call_respond_success(call, nullptr, nullptr);
    return;
  }
  if ((strcmp(method, "perform") && strcmp(method, "authorize")) || !args || fl_value_get_type(args) != FL_VALUE_TYPE_MAP ||
      !state.foreground() || state.pending) { respond(call, "unavailable"); return; }
  const char* op = string_value(fl_value_lookup_string(args, "capability"));
  const char* id = string_value(fl_value_lookup_string(args, "request"));
  auto* limit = fl_value_lookup_string(args, "timeoutMs");
  if (!op || !id || !limit || fl_value_get_type(limit) != FL_VALUE_TYPE_INT ||
      fl_value_get_int(limit) < 1 || fl_value_get_int(limit) > 45000) {
    respond(call, "failed");
    return;
  }
  const bool authorizing = !strcmp(method, "authorize");
  auto* passive = fl_value_lookup_string(args, "passive");
  if (passive && (strcmp(op, kNotificationOperation) ||
                  fl_value_get_type(passive) != FL_VALUE_TYPE_BOOL ||
                  !fl_value_get_bool(passive))) {
    respond(call, "failed");
    return;
  }
  if (!strcmp(op, kNotificationOperation)) {
    if (strlen(id) != 32 || strspn(id, "0123456789abcdef") != 32 ||
        fl_value_get_length(args) != (authorizing ? 3u : 4u) + (passive ? 1u : 0u)) {
      respond(call, "failed");
    } else if (authorizing) {
      respond(call, plugin_notification_available(app) ? "authorized" : "unavailable");
    } else {
      show_plugin_notification(app, call, fl_value_lookup_string(args, "notification"),
                               id, static_cast<int>(fl_value_get_int(limit)));
    }
    return;
  }
  if (authorizing) {
    respond(call, !strcmp(op, "client.clipboard.read") || !strcmp(op, "client.clipboard.write") ? "authorized" : "unavailable");
    return;
  }
  auto* board = gtk_clipboard_get(GDK_SELECTION_CLIPBOARD);
  if (!strcmp(op, "client.clipboard.write")) {
    const char* text = string_value(fl_value_lookup_string(args, "text"));
    if (!text || strlen(text) > 512) { respond(call, "failed"); return; }
    gtk_clipboard_set_text(board, text, -1);
    respond(call, "ok");
  } else if (!strcmp(op, "client.clipboard.read")) {
    // One new read may proceed while GTK drains a cancelled predecessor.
    if (state.outstanding >= 2) { respond(call, "unavailable"); return; }
    ++state.outstanding;
    state.request = id;
    state.pending = FL_METHOD_CALL(g_object_ref(call));
    state.expires = g_get_monotonic_time() + 1000 * fl_value_get_int(limit);
    state.timeout = g_timeout_add(static_cast<guint>(fl_value_get_int(limit)), expired, &state);
    // Request only plain UTF-8. Never ask GTK to synthesize text from a file or URI.
    auto* read = new Read{owner};
    state.current = read;
    gtk_clipboard_request_contents(board, gdk_atom_intern_static_string("UTF8_STRING"),
                                   received, read);
  } else {
    respond(call, "unavailable");
  }
}
}  // namespace

void register_device_access(GtkWindow* window, FlBinaryMessenger* messenger) {
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  g_autoptr(FlMethodChannel) channel = fl_method_channel_new(messenger, "app.ekdys/device", FL_METHOD_CODEC(codec));
  auto owner = std::make_shared<Clipboard>(window);
  g_signal_connect_data(window, "notify::is-active", G_CALLBACK(focus_changed), new Owner(owner),
      [](gpointer data, GClosure*) { delete static_cast<Owner*>(data); }, static_cast<GConnectFlags>(0));
  fl_method_channel_set_method_call_handler(channel, handle, new Owner(owner),
      [](gpointer data) { delete static_cast<Owner*>(data); });
}
