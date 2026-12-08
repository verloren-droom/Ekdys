#pragma once

#include <flutter_linux/flutter_linux.h>
#include <gtk/gtk.h>

using ClientMethodHandler = void (*)(GtkWindow*, FlMethodCall*);

void register_attachment_clipboard(FlMethodChannel* channel, GtkWindow* window,
                                   ClientMethodHandler fallback);
