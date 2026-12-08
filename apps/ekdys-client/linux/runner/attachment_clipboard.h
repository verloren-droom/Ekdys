#pragma once

#include <flutter_linux/flutter_linux.h>
#include <gtk/gtk.h>

void register_attachment_clipboard(FlMethodChannel* channel, GtkWindow* window,
                                   FlMethodChannelMethodCallHandler fallback);
