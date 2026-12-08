#pragma once

#include <flutter_linux/flutter_linux.h>
#include <gio/gio.h>

void start_client_notifications(GApplication *application);
bool handle_client_notification(GApplication *application, FlMethodCall *call);

bool plugin_notification_available(GApplication *application);
void show_plugin_notification(GApplication *application, FlMethodCall *call,
                              FlValue *labels, const char *request,
                              int remaining_ms);
// A null request cancels the foreground window's current pending delivery.
void cancel_plugin_notification(GApplication *application, const char *request);
