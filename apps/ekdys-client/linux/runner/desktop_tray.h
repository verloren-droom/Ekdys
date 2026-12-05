#ifndef RUNNER_DESKTOP_TRAY_H_
#define RUNNER_DESKTOP_TRAY_H_

#include <flutter_linux/flutter_linux.h>
#include <gtk/gtk.h>

#include <memory>

class DesktopTray {
 public:
  DesktopTray(GtkWindow* window, FlBinaryMessenger* messenger, const gchar* logo);
  ~DesktopTray();

 private:
  struct Impl;
  std::unique_ptr<Impl> impl_;
};

#endif
