#pragma once

#include <flutter_linux/flutter_linux.h>

#include <functional>

void register_workspace_windows(GtkWindow* main, FlView* view);
GtkWindow* active_client_window(GtkWindow* main);
void on_client_blur(GtkWindow* main, std::function<void()> callback);
