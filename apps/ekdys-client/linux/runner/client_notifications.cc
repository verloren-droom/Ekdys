#include "client_notifications.h"

#include <algorithm>
#include <array>
#include <cstring>
#include <memory>
#include <string>

namespace {
constexpr char kService[] = "org.freedesktop.Notifications";
constexpr char kPath[] = "/org/freedesktop/Notifications";
constexpr char kOwner[] = "ekdys-client-notifications";
constexpr int kTimeoutMs = 1500;
constexpr const char *kClientKinds[] = {"announcement", "registration",
                                       "avatarReview"};
constexpr size_t kPluginNotification = G_N_ELEMENTS(kClientKinds);

struct Notification {
  guint32 id = 0;
  bool pending = false;
  bool clear_pending = false;
};

void close_notification(GDBusConnection *bus, const char *owner, guint32 id) {
  if (id == 0 || !owner || !*owner) return;
  g_dbus_connection_call(bus, owner, kPath, kService, "CloseNotification",
                         g_variant_new("(u)", id), G_VARIANT_TYPE_UNIT,
                         G_DBUS_CALL_FLAGS_NO_AUTO_START, kTimeoutMs, nullptr,
                         nullptr, nullptr);
}

struct Notifications : std::enable_shared_from_this<Notifications> {
  explicit Notifications(GApplication *application)
      : application(application) {}
  ~Notifications() {
    if (!proxy) return;
    g_signal_handlers_disconnect_by_data(proxy, this);
    for (const auto &entry : entries) {
      close_notification(g_dbus_proxy_get_connection(proxy), owner.c_str(),
                         entry.id);
    }
    g_clear_object(&proxy);
  }

  GApplication *const application;
  GDBusProxy *proxy = nullptr;
  std::string owner;
  guint64 owner_generation = 0;
  bool ready = false;
  bool body_markup = false;
  bool actions = false;
  std::array<Notification, kPluginNotification + 1> entries{};
  std::string plugin_request;
};

using Owner = std::shared_ptr<Notifications>;
using Observer = std::weak_ptr<Notifications>;

const Owner *notifications_for(GApplication *app) {
  return app ? static_cast<Owner *>(g_object_get_data(G_OBJECT(app), kOwner))
             : nullptr;
}

struct CapabilitiesRequest {
  Observer observer;
  guint64 owner_generation;
};

void read_capabilities(GObject *source, GAsyncResult *result, gpointer data) {
  std::unique_ptr<CapabilitiesRequest> request(
      static_cast<CapabilitiesRequest *>(data));
  g_autoptr(GVariant) reply =
      g_dbus_connection_call_finish(G_DBUS_CONNECTION(source), result, nullptr);
  auto state = request->observer.lock();
  if (!state || state->owner_generation != request->owner_generation || !reply)
    return;
  g_autoptr(GVariant) capabilities = g_variant_get_child_value(reply, 0);
  GVariantIter values;
  g_variant_iter_init(&values, capabilities);
  const gchar *name = nullptr;
  while (g_variant_iter_next(&values, "&s", &name)) {
    state->body_markup |= g_str_equal(name, "body-markup");
    state->actions |= g_str_equal(name, "actions");
  }
  state->ready = true;
}

void current_owner(Notifications &state) {
  g_autofree gchar *name = g_dbus_proxy_get_name_owner(state.proxy);
  const std::string next = name ? name : "";
  if (next == state.owner) return;
  auto *bus = g_dbus_proxy_get_connection(state.proxy);
  for (auto &entry : state.entries) {
    close_notification(bus, state.owner.c_str(), entry.id);
    entry.id = 0;
    entry.clear_pending = true;
  }
  state.owner = next;
  ++state.owner_generation;
  state.ready = false;
  state.body_markup = false;
  state.actions = false;
  if (next.empty()) return;
  g_dbus_connection_call(bus, next.c_str(), kPath, kService, "GetCapabilities",
                         nullptr, G_VARIANT_TYPE("(as)"),
                         G_DBUS_CALL_FLAGS_NO_AUTO_START, kTimeoutMs, nullptr,
                         read_capabilities,
                         new CapabilitiesRequest{state.shared_from_this(),
                                                 state.owner_generation});
}

void on_signal(GDBusProxy *, const gchar *sender, const gchar *signal,
               GVariant *parameters, gpointer data) {
  auto &state = *static_cast<Notifications *>(data);
  if (!sender || state.owner != sender) return;
  guint32 id = 0;
  if (g_str_equal(signal, "NotificationClosed") &&
      g_variant_is_of_type(parameters, G_VARIANT_TYPE("(uu)"))) {
    guint32 reason = 0;
    g_variant_get(parameters, "(uu)", &id, &reason);
    for (auto &entry : state.entries)
      if (entry.id == id) entry.id = 0;
  } else if (g_str_equal(signal, "ActionInvoked") &&
             g_variant_is_of_type(parameters, G_VARIANT_TYPE("(us)"))) {
    const gchar *action = nullptr;
    g_variant_get(parameters, "(u&s)", &id, &action);
    if (!state.actions || id == 0 || !g_str_equal(action, "default")) return;
    for (const auto &entry : state.entries) {
      if (entry.id == id) {
        g_application_activate(state.application);
        return;
      }
    }
  }
}

void attach_proxy(GObject *, GAsyncResult *result, gpointer data) {
  std::unique_ptr<Observer> observer(static_cast<Observer *>(data));
  g_autoptr(GDBusProxy) proxy =
      g_dbus_proxy_new_for_bus_finish(result, nullptr);
  auto state = observer->lock();
  if (!state || !proxy) return;
  state->proxy = G_DBUS_PROXY(g_steal_pointer(&proxy));
  current_owner(*state);
  g_signal_connect(state->proxy, "g-signal", G_CALLBACK(on_signal),
                   state.get());
  g_signal_connect(state->proxy, "notify::g-name-owner",
                   G_CALLBACK(+[](GObject *, GParamSpec *, gpointer data) {
                     current_owner(*static_cast<Notifications *>(data));
                   }),
                   state.get());
}

void respond(FlMethodCall *call, bool value) {
  g_autoptr(FlValue) result = fl_value_new_bool(value);
  fl_method_call_respond_success(call, result, nullptr);
}

const gchar *string_value(FlValue *value) {
  return value && fl_value_get_type(value) == FL_VALUE_TYPE_STRING
             ? fl_value_get_string(value)
             : nullptr;
}

size_t client_kind(FlValue *value) {
  const auto *text = string_value(value);
  for (size_t index = 0; text && index < G_N_ELEMENTS(kClientKinds); ++index)
    if (g_str_equal(text, kClientKinds[index])) return index;
  return G_N_ELEMENTS(kClientKinds);
}

bool prompt(const gchar *text) {
  return text && *text && std::strlen(text) <= 512 &&
         g_utf8_validate(text, -1, nullptr);
}

bool can_notify(const Owner *state, size_t index) {
  return state && (*state)->ready && !(*state)->entries[index].pending;
}

struct Pending {
  Observer observer;
  std::string owner;
  guint64 owner_generation;
  gint64 expires;
  size_t index;
  FlMethodCall *call;

  ~Pending() { g_object_unref(call); }
};

void reply_plugin(FlMethodCall *call, const char *status) {
  g_autoptr(FlValue) reply = fl_value_new_map();
  fl_value_set_string_take(reply, "status", fl_value_new_string(status));
  fl_method_call_respond_success(call, reply, nullptr);
}

void notification_delivered(GObject *source, GAsyncResult *result,
                            gpointer data) {
  std::unique_ptr<Pending> pending(static_cast<Pending *>(data));
  auto *bus = G_DBUS_CONNECTION(source);
  g_autoptr(GVariant) reply =
      g_dbus_connection_call_finish(bus, result, nullptr);
  guint32 id = 0;
  if (reply) g_variant_get(reply, "(u)", &id);
  auto state = pending->observer.lock();
  bool accepted = false;
  const bool plugin = pending->index == kPluginNotification;
  if (state) {
    auto &entry = state->entries[pending->index];
    entry.pending = false;
    const bool same_owner =
        state->owner_generation == pending->owner_generation;
    if (plugin) state->plugin_request.clear();
    if (same_owner && !entry.clear_pending && id != 0 &&
        g_get_monotonic_time() < pending->expires) {
      entry.id = id;
      accepted = true;
    } else if (same_owner && (plugin || entry.id == id)) {
      // A timed-out replacement may have used the last confirmed ID.
      if (entry.id != id)
        close_notification(bus, pending->owner.c_str(), entry.id);
      entry.id = 0;
    }
  }
  if (!accepted) close_notification(bus, pending->owner.c_str(), id);
  if (plugin)
    reply_plugin(pending->call, accepted ? "ok" : "unknown");
  else
    respond(pending->call, accepted);
}

void notify(const Owner &state, FlMethodCall *call, size_t index,
            const gchar *title, const gchar *body, int timeout_ms = kTimeoutMs) {
  const gint64 expires =
      g_get_monotonic_time() + static_cast<gint64>(timeout_ms) * 1000;
  auto &entry = state->entries[index];
  entry.pending = true;
  entry.clear_pending = false;
  const gchar *actions[] = {"default", "", nullptr};
  const gchar *no_actions[] = {nullptr};
  GVariantBuilder hints;
  g_variant_builder_init(&hints, G_VARIANT_TYPE_VARDICT);
  g_variant_builder_add(&hints, "{sv}", "desktop-entry",
                        g_variant_new_string(g_application_get_application_id(
                            state->application)));
  g_autofree gchar *escaped =
      state->body_markup ? g_markup_escape_text(body, -1) : nullptr;
  g_dbus_connection_call(
      g_dbus_proxy_get_connection(state->proxy), state->owner.c_str(), kPath,
      kService, "Notify",
      g_variant_new("(susss^asa{sv}i)", "Ekdys", entry.id, "dialog-information",
                    title, escaped ? escaped : body,
                    state->actions ? actions : no_actions, &hints, -1),
      G_VARIANT_TYPE("(u)"), G_DBUS_CALL_FLAGS_NO_AUTO_START, timeout_ms,
      nullptr, notification_delivered,
      new Pending{state, state->owner, state->owner_generation, expires, index,
                  FL_METHOD_CALL(g_object_ref(call))});
}
}  // namespace

void start_client_notifications(GApplication *application) {
  if (g_object_get_data(G_OBJECT(application), kOwner)) return;
  auto state = std::make_shared<Notifications>(application);
  g_object_set_data_full(
      G_OBJECT(application), kOwner, new Owner(state),
      [](gpointer data) { delete static_cast<Owner *>(data); });
  g_dbus_proxy_new_for_bus(
      G_BUS_TYPE_SESSION,
      static_cast<GDBusProxyFlags>(G_DBUS_PROXY_FLAGS_DO_NOT_LOAD_PROPERTIES |
                                   G_DBUS_PROXY_FLAGS_DO_NOT_AUTO_START),
      nullptr, kService, kPath, kService, nullptr, attach_proxy,
      new Observer(state));
}

bool handle_client_notification(GApplication *app, FlMethodCall *call) {
  const auto *method = fl_method_call_get_name(call);
  auto *args = fl_method_call_get_args(call);
  const auto *state = notifications_for(app);
  if (g_str_equal(method, "notificationPermission")) {
    respond(call, args && fl_value_get_type(args) == FL_VALUE_TYPE_BOOL &&
                      state && (*state)->ready);
  } else if (g_str_equal(method, "canPostClientNotification")) {
    respond(call, client_kind(args) < G_N_ELEMENTS(kClientKinds) &&
                      state && (*state)->ready);
  } else if (g_str_equal(method, "clearClientNotification")) {
    const auto index = client_kind(args);
    if (state && index < G_N_ELEMENTS(kClientKinds)) {
      auto &entry = (*state)->entries[index];
      entry.clear_pending = true;
      if ((*state)->proxy)
        close_notification(g_dbus_proxy_get_connection((*state)->proxy),
                           (*state)->owner.c_str(), entry.id);
      entry.id = 0;
    }
    fl_method_call_respond_success(call, nullptr, nullptr);
  } else if (g_str_equal(method, "showClientNotification")) {
    if (!state || !args || fl_value_get_type(args) != FL_VALUE_TYPE_LIST ||
        fl_value_get_length(args) != 3) {
      respond(call, false);
      return true;
    }
    const auto index = client_kind(fl_value_get_list_value(args, 0));
    const auto *title = string_value(fl_value_get_list_value(args, 1));
    const auto *body = string_value(fl_value_get_list_value(args, 2));
    if (index == G_N_ELEMENTS(kClientKinds) || !can_notify(state, index) ||
        !prompt(title) || !prompt(body)) {
      respond(call, false);
    } else {
      notify(*state, call, index, title, body);
    }
  } else {
    return false;
  }
  return true;
}

bool plugin_notification_available(GApplication *app) {
  const auto *state = notifications_for(app);
  return state && (*state)->ready;
}

void show_plugin_notification(GApplication *app, FlMethodCall *call,
                              FlValue *labels, const char *request,
                              int remaining_ms) {
  const auto *state = notifications_for(app);
  if (!can_notify(state, kPluginNotification)) {
    reply_plugin(call, "unavailable");
    return;
  }
  if (!labels || fl_value_get_type(labels) != FL_VALUE_TYPE_LIST ||
      fl_value_get_length(labels) != 2) {
    reply_plugin(call, "failed");
    return;
  }
  const auto *title = string_value(fl_value_get_list_value(labels, 0));
  const auto *body = string_value(fl_value_get_list_value(labels, 1));
  if (!prompt(title) || !prompt(body)) {
    reply_plugin(call, "failed");
    return;
  }
  (*state)->plugin_request = request;
  notify(*state, call, kPluginNotification, title, body,
         std::min(remaining_ms, kTimeoutMs));
}

void cancel_plugin_notification(GApplication *app, const char *request) {
  const auto *state = notifications_for(app);
  if (!state || (*state)->plugin_request.empty() ||
      (request && (*state)->plugin_request != request))
    return;
  (*state)->entries[kPluginNotification].clear_pending = true;
}
