#pragma once

#include <flutter_linux/flutter_linux.h>
#include <gio/gio.h>

void start_client_notifications(GApplication *application);
bool handle_client_notification(GApplication *application, FlMethodCall *call);
