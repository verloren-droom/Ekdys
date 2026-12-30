#include "workspace_windows.h"

#include <epoxy/egl.h>

#include <algorithm>
#include <map>
#include <utility>
#include <vector>

#include "file_drop.h"

namespace {
constexpr char kWindows[] = "ekdys-workspace-windows";
constexpr char kClosing[] = "ekdys-workspace-closing";

// GTK on X11 leaves a GLX context current after painting. Flutter sets up
// and retires its view compositor with EGL on this same platform thread.
// Neither binding can be made current while the other owns the thread.
void release_flutter_context() {
  EGLDisplay display = eglGetCurrentDisplay();
  if (display != EGL_NO_DISPLAY)
    eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
}

void destroy_workspace(GtkWindow* window) {
  // Keep the close requests attached through the destroy signal. Both a
  // normal detach and main-window teardown must finish them exactly once.
  g_autoptr(GtkWindow) owner = GTK_WINDOW(g_object_ref(window));
  gdk_gl_context_clear_current();
  gtk_widget_destroy(GTK_WIDGET(window));
  release_flutter_context();
  g_autoptr(GPtrArray) replies = static_cast<GPtrArray*>(
      g_object_steal_data(G_OBJECT(owner), kClosing));
  if (!replies) return;
  for (guint i = 0; i < replies->len; ++i) {
    auto* call = FL_METHOD_CALL(g_ptr_array_index(replies, i));
    fl_method_call_respond_success(call, nullptr, nullptr);
  }
}

class WorkspaceWindows {
 public:
  WorkspaceWindows(GtkWindow* main, FlView* view) : main_(main), view_(view) {
    g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
    channel_ = fl_method_channel_new(
        fl_engine_get_binary_messenger(fl_view_get_engine(view)),
        "app.ekdys/workspace-window", FL_METHOD_CODEC(codec));
    fl_method_channel_set_method_call_handler(channel_, Handle, this, nullptr);
    Watch(main);
    g_signal_connect(main, "hide", G_CALLBACK(Visibility), this);
    g_signal_connect(main, "show", G_CALLBACK(Visibility), this);
  }

  ~WorkspaceWindows() {
    fl_method_channel_set_method_call_handler(channel_, nullptr, nullptr, nullptr);
    g_clear_object(&channel_);
    g_signal_handlers_disconnect_by_data(main_, this);
    Blur(active_);
    for (const auto& entry : children_) {
      g_signal_handlers_disconnect_by_data(entry.second, this);
      destroy_workspace(entry.second);
    }
  }

  GtkWindow* Active() const {
    return active_ && gtk_window_is_active(active_) &&
                   gtk_widget_get_mapped(GTK_WIDGET(active_))
               ? active_ : nullptr;
  }

  void OnBlur(std::function<void()> callback) {
    blur_.push_back(std::move(callback));
  }

 private:
  void Blur(GtkWindow* window) {
    if (!window || active_ != window) return;
    active_ = nullptr;
    for (const auto& callback : blur_) callback();
  }

  void Watch(GtkWindow* window) {
    g_signal_connect(window, "notify::is-active", G_CALLBACK(Focus), this);
    g_signal_connect(window, "unmap", G_CALLBACK(Unmap), this);
    Focus(window, nullptr, this);
  }

  static void Focus(GtkWindow* window, GParamSpec*, gpointer data) {
    auto& self = *static_cast<WorkspaceWindows*>(data);
    if (!gtk_window_is_active(window)) {
      self.Blur(window);
    } else if (self.active_ != window) {
      self.Blur(self.active_);
      self.active_ = window;
    }
  }

  static void Unmap(GtkWindow* window, gpointer data) {
    static_cast<WorkspaceWindows*>(data)->Blur(window);
  }

  static void Visibility(GtkWidget* main, gpointer data) {
    auto& self = *static_cast<WorkspaceWindows*>(data);
    for (const auto& entry : self.children_) {
      if (g_object_get_data(G_OBJECT(entry.second), kClosing)) continue;
      gtk_widget_set_visible(GTK_WIDGET(entry.second), gtk_widget_get_visible(main));
    }
  }

  static void Closed(GtkWindow* window, gpointer data) {
    auto& self = *static_cast<WorkspaceWindows*>(data);
    g_signal_handlers_disconnect_by_data(window, &self);
    self.Blur(window);
    auto it = std::find_if(self.children_.begin(), self.children_.end(),
                           [window](const auto& entry) { return entry.second == window; });
    if (it == self.children_.end()) return;
    const auto id = it->first;
    self.children_.erase(it);
    if (!g_object_get_data(G_OBJECT(window), kClosing)) {
      g_autoptr(FlValue) value = fl_value_new_int(id);
      fl_method_channel_invoke_method(self.channel_, "closed", value, nullptr,
                                      nullptr, nullptr);
    }
  }

  // GTK destroys the renderer even if Flutter is still compositing a frame.
  // Hide immediately, but keep the view alive until Dart retires that frame.
  void Close(GtkWindow* window, FlMethodCall* request = nullptr) {
    auto* replies = static_cast<GPtrArray*>(g_object_get_data(G_OBJECT(window), kClosing));
    const bool closing = replies != nullptr;
    if (!closing) {
      replies = g_ptr_array_new_with_free_func(g_object_unref);
      g_object_set_data_full(G_OBJECT(window), kClosing, replies, [](gpointer data) {
        g_ptr_array_unref(static_cast<GPtrArray*>(data));
      });
    }
    if (request) g_ptr_array_add(replies, g_object_ref(request));
    if (closing) return;
    auto* view = FL_VIEW(gtk_bin_get_child(GTK_BIN(window)));
    g_autoptr(FlValue) value = fl_value_new_int(fl_view_get_id(view));
    gtk_widget_hide(GTK_WIDGET(window));
    if (gtk_widget_get_visible(GTK_WIDGET(main_))) gtk_window_present(main_);
    fl_method_channel_invoke_method(channel_, "detach", value, nullptr,
                                    Detached, g_object_ref(window));
  }

  static void Detached(GObject* channel, GAsyncResult* result, gpointer data) {
    g_autoptr(GtkWindow) window = GTK_WINDOW(data);
    g_autoptr(FlMethodResponse) response = fl_method_channel_invoke_method_finish(
        FL_METHOD_CHANNEL(channel), result, nullptr);
    if (g_object_get_data(G_OBJECT(window), kClosing)) destroy_workspace(window);
  }

  static gboolean CloseRequested(GtkWindow* window, GdkEvent*, gpointer data) {
    static_cast<WorkspaceWindows*>(data)->Close(window);
    return TRUE;
  }

  FlValue* Open(FlValue* title) {
    if (!gtk_widget_get_mapped(GTK_WIDGET(main_)) || !title ||
        fl_value_get_type(title) != FL_VALUE_TYPE_STRING) return nullptr;
    const auto* text = fl_value_get_string(title);
    if (!*text) return nullptr;

    auto* window = GTK_WINDOW(gtk_application_window_new(gtk_window_get_application(main_)));
    gtk_window_set_title(window, text);
    gtk_window_set_icon(window, gtk_window_get_icon(main_));
    gtk_window_set_default_size(window, 680, 480);
    gtk_widget_set_size_request(GTK_WIDGET(window), 320, 230);
    gtk_widget_realize(GTK_WIDGET(window));
    gdk_gl_context_clear_current();
    auto* view = fl_view_new_for_engine(fl_view_get_engine(view_));
    gtk_container_add(GTK_CONTAINER(window), GTK_WIDGET(view));
    const auto id = fl_view_get_id(view);
    if (id < 0 || !children_.emplace(id, window).second) {
      destroy_workspace(window);
      return nullptr;
    }
    Watch(window);
    g_signal_connect(window, "delete-event", G_CALLBACK(CloseRequested), this);
    g_signal_connect(window, "destroy", G_CALLBACK(Closed), this);
    attach_file_drop(view_, view);
    gtk_widget_show(GTK_WIDGET(view));
    gtk_widget_realize(GTK_WIDGET(view));
    release_flutter_context();
    gtk_widget_grab_focus(GTK_WIDGET(view));
    gtk_window_present(window);
    return fl_value_new_int(id);
  }

  static void Handle(FlMethodChannel*, FlMethodCall* call, gpointer data) {
    auto& self = *static_cast<WorkspaceWindows*>(data);
    const auto* method = fl_method_call_get_name(call);
    FlValue* args = fl_method_call_get_args(call);
    g_autoptr(FlValue) result = nullptr;
    if (g_str_equal(method, "supported")) {
      result = fl_value_new_bool(true);
    } else if (g_str_equal(method, "open")) {
      result = self.Open(args);
    } else if (g_str_equal(method, "focusMain")) {
      gtk_window_present(self.main_);
    } else if (g_str_equal(method, "focus") || g_str_equal(method, "close")) {
      if (args && fl_value_get_type(args) == FL_VALUE_TYPE_INT) {
        auto it = self.children_.find(fl_value_get_int(args));
        if (it != self.children_.end()) {
          if (g_str_equal(method, "close")) {
            self.Close(it->second, call);
            return;
          }
          if (!g_object_get_data(G_OBJECT(it->second), kClosing) &&
              gtk_widget_get_visible(GTK_WIDGET(self.main_)))
            gtk_window_present(it->second);
        }
      }
    } else {
      fl_method_call_respond_not_implemented(call, nullptr);
      return;
    }
    fl_method_call_respond_success(call, result, nullptr);
  }

  GtkWindow* main_;
  FlView* view_;
  FlMethodChannel* channel_;
  GtkWindow* active_ = nullptr;
  std::vector<std::function<void()>> blur_;
  std::map<int64_t, GtkWindow*> children_;
};

WorkspaceWindows* windows(GtkWindow* main) {
  return main ? static_cast<WorkspaceWindows*>(g_object_get_data(G_OBJECT(main), kWindows))
              : nullptr;
}
}  // namespace

void register_workspace_windows(GtkWindow* main, FlView* view) {
  g_object_set_data_full(G_OBJECT(main), kWindows, new WorkspaceWindows(main, view),
                         [](gpointer data) { delete static_cast<WorkspaceWindows*>(data); });
  g_signal_connect(main, "destroy", G_CALLBACK(+[](GtkWindow* window, gpointer) {
    g_object_set_data(G_OBJECT(window), kWindows, nullptr);
  }), nullptr);
}

GtkWindow* active_client_window(GtkWindow* main) {
  auto* state = windows(main);
  return state ? state->Active() : nullptr;
}

void on_client_blur(GtkWindow* main, std::function<void()> callback) {
  windows(main)->OnBlur(std::move(callback));
}
