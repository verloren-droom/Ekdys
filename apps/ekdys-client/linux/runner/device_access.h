#pragma once

#include <flutter_linux/flutter_linux.h>
#include <gtk/gtk.h>

void register_device_access(GtkWindow* window, FlBinaryMessenger* messenger);
