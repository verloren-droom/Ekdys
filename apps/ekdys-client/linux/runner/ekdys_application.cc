#include "ekdys_application.h"

#include <flutter_linux/flutter_linux.h>

#include <algorithm>

#include "account_window.h"
#include "attachment_clipboard.h"
#include "client_notifications.h"
#include "flutter/generated_plugin_registrant.h"
#include "desktop_tray.h"
#include "device_access.h"
#include "review_document.h"
#include "file_drop.h"
#include "keyboard_presence.h"
#include "launch_at_login.h"
#ifdef EKDYS_GSTREAMER
#include "local_media.h"
#endif
#include "sidebar_button.h"
#include "workspace_windows.h"

struct _EkdysApplication {
  GtkApplication parent_instance;
  char** dart_entrypoint_arguments;
  gboolean plugin_preview;
  GtkWidget* main_window;
  DesktopTray* tray;
};

G_DEFINE_TYPE(EkdysApplication, ekdys_application, GTK_TYPE_APPLICATION)

static constexpr int kMinimumContentWidth = 800;
static constexpr int kMinimumContentHeight = 520;

static gboolean update_minimum_size(GtkWidget* widget, GdkEventConfigure*,
                                    gpointer) {
  GdkDisplay* display = gtk_widget_get_display(widget);
  GdkWindow* surface = gtk_widget_get_window(widget);
  GdkMonitor* monitor = surface
                            ? gdk_display_get_monitor_at_window(display, surface)
                            : gdk_display_get_primary_monitor(display);
  GdkGeometry geometry{};
  geometry.min_width = kMinimumContentWidth;
  geometry.min_height = kMinimumContentHeight;
  if (monitor) {
    GdkRectangle area{};
    gdk_monitor_get_workarea(monitor, &area);
    geometry.min_width = std::max(1, std::min(area.width, geometry.min_width));
    geometry.min_height = std::max(1, std::min(area.height, geometry.min_height));
  }
  if (GPOINTER_TO_INT(g_object_get_data(G_OBJECT(widget), "minimum-width")) != geometry.min_width ||
      GPOINTER_TO_INT(g_object_get_data(G_OBJECT(widget), "minimum-height")) != geometry.min_height) {
    g_object_set_data(G_OBJECT(widget), "minimum-width", GINT_TO_POINTER(geometry.min_width));
    g_object_set_data(G_OBJECT(widget), "minimum-height", GINT_TO_POINTER(geometry.min_height));
    gtk_window_set_geometry_hints(GTK_WINDOW(widget), nullptr, &geometry, GDK_HINT_MIN_SIZE);
  }
  return FALSE;
}

// Called when first Flutter frame received.
static void on_first_frame(EkdysApplication*, FlView* view) {
  gtk_widget_show(gtk_widget_get_toplevel(GTK_WIDGET(view)));
}

// Implements GApplication::activate.
static void ekdys_application_activate(GApplication* application) {
  EkdysApplication* self = EKDYS_APPLICATION(application);

  if (self->main_window) {
    gtk_window_present(GTK_WINDOW(self->main_window));
    return;
  }
  GtkWindow* window =
      GTK_WINDOW(gtk_application_window_new(GTK_APPLICATION(application)));
  self->main_window = GTK_WIDGET(window);
  g_signal_connect(window, "destroy", G_CALLBACK(gtk_widget_destroyed),
                   &self->main_window);
  if (self->plugin_preview) {
    gtk_window_set_default_size(window, 680, 580);
    gtk_widget_set_size_request(GTK_WIDGET(window), 320, 230);
  } else {
    gtk_window_set_default_size(window, 1280, 720);
    update_minimum_size(GTK_WIDGET(window), nullptr, nullptr);
    g_signal_connect(window, "configure-event", G_CALLBACK(update_minimum_size), nullptr);
  }

  gtk_window_set_title(window, "Ekdys");

  g_autoptr(FlDartProject) project = fl_dart_project_new();
  g_autofree gchar* logo = g_build_filename(fl_dart_project_get_assets_path(project),
                                           "assets", "brand", "logo.png", nullptr);
  g_autoptr(GError) icon_error = nullptr;
  if (!gtk_window_set_icon_from_file(window, logo, &icon_error)) {
    g_warning("Ekdys window icon: %s", icon_error->message);
  }
  fl_dart_project_set_dart_entrypoint_arguments(
      project, self->dart_entrypoint_arguments);

  FlView* view = fl_view_new(project);
  if (!self->plugin_preview) {
    register_sidebar_button(window, view);
    // FlView consumes delete-event when realized. A connected tray must get
    // the first chance to hide the window and leave normal exit to Flutter.
    delete self->tray;
    self->tray = new DesktopTray(
        window, fl_engine_get_binary_messenger(fl_view_get_engine(view)), logo);
  }
  GdkRGBA background_color;
  // Background defaults to black, override it here if necessary, e.g. #00000000
  // for transparent.
  gdk_rgba_parse(&background_color, "#000000");
  fl_view_set_background_color(view, &background_color);
  gtk_widget_show(GTK_WIDGET(view));
  gtk_container_add(GTK_CONTAINER(window), GTK_WIDGET(view));

  // Show the window when Flutter renders.
  // Requires the view to be realized so we can start rendering.
  g_signal_connect_swapped(view, "first-frame", G_CALLBACK(on_first_frame),
                           self);
  gtk_widget_realize(GTK_WIDGET(view));

  if (self->plugin_preview) {
    gtk_widget_grab_focus(GTK_WIDGET(view));
    return;
  }
  fl_register_plugins(FL_PLUGIN_REGISTRY(view));
  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  g_autoptr(FlMethodChannel) client = fl_method_channel_new(
      fl_engine_get_binary_messenger(fl_view_get_engine(view)), "app.ekdys/client", FL_METHOD_CODEC(codec));
  start_client_notifications(window);
  register_file_drop(view);
  register_workspace_windows(window, view);
  register_attachment_clipboard(client, window, [](GtkWindow* window, FlMethodCall* call) {
    if (handle_client_notification(window, call)) return;
    if (g_str_equal(fl_method_call_get_name(call), "reviewedDocumentMode")) {
      g_autoptr(FlValue) mode = fl_value_new_string("local");
      fl_method_call_respond_success(call, mode, nullptr);
    } else if (g_str_equal(fl_method_call_get_name(call), "openReviewedDocument") ||
               g_str_equal(fl_method_call_get_name(call), "saveReviewedDocument") ||
               g_str_equal(fl_method_call_get_name(call), "writeDocumentCopy")) {
      review_document(call);
    } else if (g_str_equal(fl_method_call_get_name(call), "pluginDirectorySelection")) {
      g_autoptr(FlValue) mode = fl_value_new_string("path");
      fl_method_call_respond_success(call, mode, nullptr);
    } else if (g_str_equal(fl_method_call_get_name(call), "getLaunchAtLogin") ||
               g_str_equal(fl_method_call_get_name(call), "setLaunchAtLogin")) {
      const bool setting = g_str_equal(fl_method_call_get_name(call), "setLaunchAtLogin");
      FlValue* argument = fl_method_call_get_args(call);
      if ((setting && (!argument || fl_value_get_type(argument) != FL_VALUE_TYPE_BOOL)) ||
          (!setting && argument && fl_value_get_type(argument) != FL_VALUE_TYPE_NULL)) {
        fl_method_call_respond_error(call, "launch_at_login_invalid", nullptr, nullptr, nullptr);
        return;
      }
      const bool enabled = setting && fl_value_get_bool(argument);
      g_autofree gchar* executable = g_file_read_link("/proc/self/exe", nullptr);
      g_autoptr(FlValue) status = fl_value_new_string(launch_at_login(
          g_get_user_config_dir(), executable, setting ? &enabled : nullptr));
      fl_method_call_respond_success(call, status, nullptr);
    } else {
      fl_method_call_respond_not_implemented(call, nullptr);
    }
  });
  register_account_window(window, fl_engine_get_binary_messenger(fl_view_get_engine(view)));
  register_keyboard_presence(view);
#ifdef EKDYS_GSTREAMER
  register_local_media(view);
#endif
  register_device_access(window, fl_engine_get_binary_messenger(fl_view_get_engine(view)));

  gtk_widget_grab_focus(GTK_WIDGET(view));
}

// Implements GApplication::local_command_line.
static gboolean ekdys_application_local_command_line(GApplication* application,
                                                     gchar*** arguments,
                                                     int* exit_status) {
  EkdysApplication* self = EKDYS_APPLICATION(application);
  // Strip out the first argument as it is the binary name.
  self->dart_entrypoint_arguments = g_strdupv(*arguments + 1);
  self->plugin_preview = g_strv_length(self->dart_entrypoint_arguments) == 1 &&
      g_str_equal(self->dart_entrypoint_arguments[0], "--plugin-preview");
  if (self->plugin_preview) {
    g_application_set_flags(application, G_APPLICATION_NON_UNIQUE);
  }

  g_autoptr(GError) error = nullptr;
  if (!g_application_register(application, nullptr, &error)) {
    g_warning("Failed to register: %s", error->message);
    *exit_status = 1;
    return TRUE;
  }

  g_application_activate(application);
  *exit_status = 0;

  return TRUE;
}

// Implements GObject::dispose.
static void ekdys_application_dispose(GObject* object) {
  EkdysApplication* self = EKDYS_APPLICATION(object);
  delete self->tray;
  self->tray = nullptr;
  g_clear_pointer(&self->dart_entrypoint_arguments, g_strfreev);
  G_OBJECT_CLASS(ekdys_application_parent_class)->dispose(object);
}

static void ekdys_application_class_init(EkdysApplicationClass* klass) {
  G_APPLICATION_CLASS(klass)->activate = ekdys_application_activate;
  G_APPLICATION_CLASS(klass)->local_command_line =
      ekdys_application_local_command_line;
  G_OBJECT_CLASS(klass)->dispose = ekdys_application_dispose;
}

static void ekdys_application_init(EkdysApplication*) {}

EkdysApplication* ekdys_application_new() {
  // Set the program name to the application ID, which helps various systems
  // like GTK and desktop environments map this running application to its
  // corresponding .desktop file. This ensures better integration by allowing
  // the application to be recognized beyond its binary name.
  g_set_prgname(APPLICATION_ID);

  return EKDYS_APPLICATION(g_object_new(ekdys_application_get_type(),
                                     "application-id", APPLICATION_ID, "flags",
                                     static_cast<GApplicationFlags>(0), nullptr));
}
