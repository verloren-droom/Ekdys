// Run only on a private session bus and Xvfb. The client uses its real GTK
// window, AppIndicator, device channel and notification delivery callbacks.
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <gio/gio.h>

namespace {
constexpr char kPanel[] = "org.kde.StatusNotifierWatcher";
constexpr char kNotifications[] = "org.freedesktop.Notifications";
constexpr char kPath[] = "/org/freedesktop/Notifications";
constexpr char kInterfaces[] = R"(
<node>
  <interface name="org.kde.StatusNotifierWatcher">
    <method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
  </interface>
  <interface name="org.freedesktop.Notifications">
    <method name="GetCapabilities"><arg type="as" direction="out"/></method>
    <method name="Notify">
      <arg type="s"/><arg type="u"/><arg type="s"/><arg type="s"/><arg type="s"/>
      <arg type="as"/><arg type="a{sv}"/><arg type="i"/><arg type="u" direction="out"/>
    </method>
    <method name="CloseNotification"><arg type="u"/></method>
  </interface>
</node>)";

struct Session {
  GMainLoop* loop;
  GDBusConnection* bus;
  guint panel;
  guint alerts = 0;
  GOutputStream* input = nullptr;
  gulong pid = 0;
  unsigned services = 0;
  unsigned probes = 0;
  unsigned deliveries = 0;
  unsigned clicked_closed = 0;
  GDBusMethodInvocation* delayed = nullptr;
  bool late_closed = false;
  bool verified = false;
};

void Handle(GDBusConnection*, const gchar*, const gchar*, const gchar*, const gchar* method,
            GVariant* args, GDBusMethodInvocation* call, gpointer data) {
  auto& session = *static_cast<Session*>(data);
  GVariant* reply = nullptr;
  if (g_str_equal(method, "GetCapabilities")) {
    if (++session.probes == 1) {
      g_dbus_method_invocation_return_error(call, G_DBUS_ERROR, G_DBUS_ERROR_FAILED,
                                            "Service starting");
      return;
    }
    const gchar* features[] = {"body", "body-markup", "actions", nullptr};
    reply = g_variant_new("(^as)", features);
  } else if (g_str_equal(method, "Notify")) {
    ++session.deliveries;
    g_assert_cmpuint(session.deliveries, <=, 2);
    guint32 replaces;
    g_variant_get_child(args, 1, "u", &replaces);
    g_assert_cmpuint(replaces, ==, 0);
    const gchar *title, *body;
    g_variant_get_child(args, 3, "&s", &title);
    g_variant_get_child(args, 4, "&s", &body);
    g_assert_cmpstr(title, ==, "Ekdys");
    g_assert_cmpstr(body, ==, "Check &lt;inbox&gt;");
    if (session.deliveries == 2) {
      g_assert_cmpuint(session.clicked_closed, ==, 1);
      // Keep the reply until the client observes that this service is gone.
      // Waiting for the old call to time out would lose its notification ID.
      session.delayed = call;
      g_bus_unown_name(session.alerts);
      session.alerts = 0;
      return;
    }
    reply = g_variant_new("(u)", 91u);
  } else if (g_str_equal(method, "CloseNotification")) {
    guint32 id;
    g_variant_get(args, "(u)", &id);
    if (id == 91u) ++session.clicked_closed;
    if (id == 92u) session.late_closed = true;
  }
  g_dbus_method_invocation_return_value(call, reply);
}

// A hidden window must keep its view alive. Check the native mapping of both
// windows as well as the Dart view count before and after each restoration.
unsigned MappedWindows(Display* display, gulong pid, Window& main) {
  Window root, parent, *children;
  unsigned count;
  g_assert_true(XQueryTree(display, DefaultRootWindow(display), &root, &parent, &children, &count));
  main = None;
  unsigned mapped = 0;
  const auto owner = XInternAtom(display, "_NET_WM_PID", False);
  for (unsigned i = 0; i < count; ++i) {
    XWindowAttributes attributes{};
    if (!XGetWindowAttributes(display, children[i], &attributes) ||
        attributes.map_state != IsViewable || attributes.override_redirect)
      continue;
    Atom type;
    int format;
    unsigned long length, rest;
    unsigned char* value = nullptr;
    if (XGetWindowProperty(display, children[i], owner, 0, 1, False, XA_CARDINAL, &type, &format,
                           &length, &rest, &value) == Success &&
        type == XA_CARDINAL && format == 32 && length == 1 &&
        *reinterpret_cast<gulong*>(value) == pid) {
      ++mapped;
      char* title = nullptr;
      XFetchName(display, children[i], &title);
      if (g_strcmp0(title, "Workspace open at application exit") != 0) {
        g_assert_cmpuint(main, ==, None);
        main = children[i];
      }
      XFree(title);
    }
    XFree(value);
  }
  XFree(children);
  return mapped;
}

void CheckWindows(gulong pid, bool visible, bool close = false) {
  auto* display = XOpenDisplay(nullptr);
  g_assert_nonnull(display);
  // Flutter can report a lifecycle transition before X11 has processed the
  // GTK requests. Subscribe before taking the snapshot to avoid lost events.
  XSelectInput(display, DefaultRootWindow(display), SubstructureNotifyMask);
  Window main;
  while (MappedWindows(display, pid, main) != (visible ? 2u : 0u)) {
    XEvent change;
    XNextEvent(display, &change);
  }
  if (!close) {
    XCloseDisplay(display);
    return;
  }
  g_assert_cmpuint(main, !=, None);
  XEvent event{};
  event.xclient.window = main;
  event.xclient.type = ClientMessage;
  event.xclient.message_type = XInternAtom(display, "WM_PROTOCOLS", False);
  event.xclient.format = 32;
  event.xclient.data.l[0] = XInternAtom(display, "WM_DELETE_WINDOW", False);
  g_assert_true(XSendEvent(display, event.xclient.window, False, NoEventMask, &event));
  XCloseDisplay(display);
}

void Output(GObject* source, GAsyncResult* result, gpointer data) {
  auto& session = *static_cast<Session*>(data);
  auto* output = G_DATA_INPUT_STREAM(source);
  g_autofree gchar* line = g_data_input_stream_read_line_finish(output, result, nullptr, nullptr);
  if (!line) {
    g_main_loop_quit(session.loop);
    return;
  }
  g_print("%s\n", line);
  if (g_str_equal(line, "Close to tray")) {
    CheckWindows(session.pid, true, true);
  } else if (g_str_equal(line, "Click notification")) {
    CheckWindows(session.pid, false);
    g_assert_cmpuint(session.deliveries, ==, 1);
    // Duplicate activations must not withdraw a notification twice.
    for (int i = 0; i < 2; ++i) {
      g_assert_true(g_dbus_connection_emit_signal(session.bus, nullptr, kPath, kNotifications,
                                                  "ActionInvoked",
                                                  g_variant_new("(us)", 91u, "default"), nullptr));
    }
  } else if (g_str_equal(line, "Disconnect panel")) {
    CheckWindows(session.pid, false);
    g_assert_nonnull(session.delayed);
    g_dbus_method_invocation_return_value(g_steal_pointer(&session.delayed),
                                          g_variant_new("(u)", 92u));
    g_bus_unown_name(session.panel);
    session.panel = 0;
  } else if (g_str_equal(line, "Verified tray delivery, click and panel loss")) {
    CheckWindows(session.pid, true);
    session.verified = true;
    g_assert_true(g_output_stream_write_all(session.input, "1", 1, nullptr, nullptr, nullptr));
  }
  g_data_input_stream_read_line_async(output, G_PRIORITY_DEFAULT, nullptr, Output, data);
}
}  // namespace

int main(int argc, char** argv) {
  g_assert_cmpint(argc, ==, 2);
  g_setenv("EKDYS_TEST_TRAY", "1", TRUE);
  g_autoptr(GMainLoop) loop = g_main_loop_new(nullptr, FALSE);
  g_autoptr(GDBusConnection) bus = g_bus_get_sync(G_BUS_TYPE_SESSION, nullptr, nullptr);
  g_assert_nonnull(bus);
  g_autoptr(GDBusNodeInfo) api = g_dbus_node_info_new_for_xml(kInterfaces, nullptr);
  g_assert_nonnull(api);
  Session session{loop, bus, 0};
  GDBusInterfaceVTable table{};
  table.method_call = Handle;
  auto serve = [&](const char* name, const char* path) {
    auto* iface = g_dbus_node_info_lookup_interface(api, name);
    g_assert_cmpuint(
        g_dbus_connection_register_object(bus, path, iface, &table, &session, nullptr, nullptr), !=,
        0);
    return g_bus_own_name_on_connection(
        bus, name, G_BUS_NAME_OWNER_FLAGS_DO_NOT_QUEUE,
        [](GDBusConnection*, const gchar*, gpointer data) {
          ++static_cast<Session*>(data)->services;
        },
        [](GDBusConnection*, const gchar* name, gpointer) {
          g_error("Could not own %s on the isolated bus", name);
        },
        &session, nullptr);
  };
  session.panel = serve(kPanel, "/StatusNotifierWatcher");
  session.alerts = serve(kNotifications, kPath);
  while (session.services < 2) g_main_context_iteration(nullptr, TRUE);
  const auto pipes = static_cast<GSubprocessFlags>(G_SUBPROCESS_FLAGS_STDOUT_PIPE |
                                                  G_SUBPROCESS_FLAGS_STDIN_PIPE);
  g_autoptr(GSubprocess) app = g_subprocess_new(pipes, nullptr, argv[1], nullptr);
  g_assert_nonnull(app);
  session.input = g_subprocess_get_stdin_pipe(app);
  session.pid = g_ascii_strtoull(g_subprocess_get_identifier(app), nullptr, 10);
  g_autoptr(GDataInputStream) output = g_data_input_stream_new(g_subprocess_get_stdout_pipe(app));
  g_data_input_stream_read_line_async(output, G_PRIORITY_DEFAULT, nullptr, Output, &session);
  g_main_loop_run(loop);
  g_autoptr(GError) error = nullptr;
  if (!g_subprocess_wait_check(app, nullptr, &error))
    g_error("GTK client failed at exit: %s", error->message);
  g_assert_true(session.verified);
  g_assert_cmpuint(session.probes, ==, 2);
  g_assert_cmpuint(session.panel, ==, 0);
  g_assert_cmpuint(session.alerts, ==, 0);
  g_assert_cmpuint(session.deliveries, ==, 2);
  g_assert_cmpuint(session.clicked_closed, ==, 1);
  g_assert_true(session.late_closed);
}
