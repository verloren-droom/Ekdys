#pragma once

#include <flutter_linux/flutter_linux.h>
#include <gtk/gtk.h>

void start_client_notifications(GtkWindow *window);
bool handle_client_notification(GtkWindow *window, FlMethodCall *call);

void check_plugin_notification(GtkWindow *window, FlMethodCall *call);
bool plugin_notification_available(GtkWindow *window);
void show_plugin_notification(GtkWindow *window, FlMethodCall *call,
                              FlValue *labels, const char *request,
                              int remaining_ms, bool passive);
// A null request cancels the foreground window's current pending delivery.
void cancel_plugin_notification(GtkWindow *window, const char *request);
