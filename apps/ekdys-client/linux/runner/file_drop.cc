#include "file_drop.h"

#include <cmath>
#include <cstring>
#include <map>
#include <memory>
#include <string>

#include "../../desktop/file_drop_types.h"

namespace {

constexpr guint kDropTimeoutMs = 2000;
constexpr char kFileDrop[] = "ekdys-file-drop";

struct Region {
  int64_t view;
  file_drop::Kind kind;
  double x, y, width, height;

  bool Contains(int left, int top) const {
    return left >= x && left < x + width && top >= y && top < y + height;
  }
};

class FileDrop : public std::enable_shared_from_this<FileDrop> {
 public:
  explicit FileDrop(FlView* view) {
    g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
    auto* messenger = fl_engine_get_binary_messenger(fl_view_get_engine(view));
    channel_ = fl_method_channel_new(messenger, "app.ekdys/file-drop",
                                     FL_METHOD_CODEC(codec));
    fl_method_channel_set_method_call_handler(channel_, Handle, this, nullptr);
  }

  ~FileDrop() { Close(); }

  void Close() {
    if (channel_)
      fl_method_channel_set_method_call_handler(channel_, nullptr, nullptr,
                                                nullptr);
    g_clear_object(&channel_);
    Finish(false);
    g_clear_object(&query_);
  }

  void Detach(GtkWidget* widget) {
    auto view = fl_view_get_id(FL_VIEW(widget));
    g_signal_handlers_disconnect_by_data(widget, this);
    if (widget_ == widget) Finish(false);
    for (auto it = regions_.begin(); it != regions_.end();) {
      if (it->second.view == view) {
        if (it->first == highlight_) Highlight(0);
        it = regions_.erase(it);
      } else {
        ++it;
      }
    }
  }

  static gboolean Motion(GtkWidget* widget, GdkDragContext* context, gint x,
                         gint y, guint time, gpointer data) {
    auto& self = *static_cast<FileDrop*>(data);
    const auto id = self.Target(widget, context, x, y);
    self.Highlight(id);
    gdk_drag_status(context,
                    id ? GDK_ACTION_COPY : static_cast<GdkDragAction>(0), time);
    return TRUE;
  }

  static void Leave(GtkWidget*, GdkDragContext*, guint, gpointer data) {
    static_cast<FileDrop*>(data)->Highlight(0);
  }

  static gboolean Drop(GtkWidget* widget, GdkDragContext* context, gint x,
                       gint y, guint time, gpointer data) {
    auto& self = *static_cast<FileDrop*>(data);
    const auto id = self.Target(widget, context, x, y);
    self.Highlight(0);
    if (!id) return FALSE;
    self.widget_ = widget;
    self.context_ = GDK_DRAG_CONTEXT(g_object_ref(context));
    self.id_ = id;
    self.x_ = x;
    self.y_ = y;
    self.time_ = time;
    self.timeout_ = g_timeout_add(kDropTimeoutMs, Expire, &self);
    gtk_drag_get_data(widget, context, self.uri_list_, time);
    return TRUE;
  }

  static void Received(GtkWidget* widget, GdkDragContext* context, gint, gint,
                       GtkSelectionData* selection, guint, guint,
                       gpointer data) {
    auto& self = *static_cast<FileDrop*>(data);
    if (self.widget_ != widget || self.context_ != context || self.query_) return;
    const gint size = gtk_selection_data_get_length(selection);
    if (size <= 0 || size > 128 * 1024 ||
        gtk_selection_data_get_data_type(selection) != self.uri_list_ ||
        gtk_selection_data_get_format(selection) != 8) {
      self.Finish(false);
      return;
    }
    g_auto(GStrv) uris = gtk_selection_data_get_uris(selection);
    g_autofree gchar* host = nullptr;
    g_autofree gchar* path = uris && uris[0] && !uris[1]
                                 ? g_filename_from_uri(uris[0], &host, nullptr)
                                 : nullptr;
    if (!path || (host && g_ascii_strcasecmp(host, "localhost") != 0) ||
        !g_path_is_absolute(path) || std::strlen(path) >= 32768 ||
        !g_utf8_validate(path, -1, nullptr)) {
      self.Finish(false);
      return;
    }
    self.query_ = g_cancellable_new();
    self.path_ = path;
    g_autoptr(GFile) file = g_file_new_for_path(path);
    g_file_query_info_async(
        file, G_FILE_ATTRIBUTE_STANDARD_TYPE,
        G_FILE_QUERY_INFO_NOFOLLOW_SYMLINKS, G_PRIORITY_DEFAULT, self.query_,
        Metadata, new std::weak_ptr<FileDrop>(self.shared_from_this()));
  }

 private:
  static void Handle(FlMethodChannel*, FlMethodCall* call, gpointer data) {
    auto& self = *static_cast<FileDrop*>(data);
    const char* method = fl_method_call_get_name(call);
    if (g_str_equal(method, "payload")) {
      g_autoptr(FlValue) mode = fl_value_new_string("path");
      fl_method_call_respond_success(call, mode, nullptr);
    } else if (g_str_equal(method, "region")) {
      if (self.UpdateRegion(fl_method_call_get_args(call)))
        fl_method_call_respond_success(call, nullptr, nullptr);
      else
        fl_method_call_respond_error(call, "file_drop_region_invalid", nullptr,
                                     nullptr, nullptr);
    } else {
      fl_method_call_respond_not_implemented(call, nullptr);
    }
  }

  bool UpdateRegion(FlValue* args) {
    if (!args || fl_value_get_type(args) != FL_VALUE_TYPE_LIST) return false;
    const size_t size = fl_value_get_length(args);
    if (size != 1 && size != 7) return false;
    auto* id_value = fl_value_get_list_value(args, 0);
    if (fl_value_get_type(id_value) != FL_VALUE_TYPE_INT) return false;
    const auto id = fl_value_get_int(id_value);
    if (id <= 0) return false;
    if (size == 1) {
      regions_.erase(id);
      if (highlight_ == id) Highlight(0);
      if (id_ == id) Finish(false);
      return true;
    }
    auto* kind_value = fl_value_get_list_value(args, 1);
    if (fl_value_get_type(kind_value) != FL_VALUE_TYPE_STRING ||
        fl_value_get_type(fl_value_get_list_value(args, 2)) !=
            FL_VALUE_TYPE_INT)
      return false;
    const auto kind = file_drop::ParseKind(fl_value_get_string(kind_value));
    if (kind == file_drop::Kind::invalid) return false;
    double coordinates[4]{};
    for (size_t index = 0; index < 4; ++index) {
      auto* value = fl_value_get_list_value(args, index + 3);
      if (fl_value_get_type(value) != FL_VALUE_TYPE_FLOAT) return false;
      const double number = fl_value_get_float(value);
      if (!std::isfinite(number) || number < 0 || number > 32768) return false;
      coordinates[index] = number;
    }
    if (coordinates[2] <= 0 || coordinates[3] <= 0 ||
        (regions_.size() == 64 && regions_.count(id) == 0))
      return false;
    const auto view = fl_value_get_int(fl_value_get_list_value(args, 2));
    if (view < 0) return false;
    const auto previous = regions_.find(id);
    if (previous != regions_.end() &&
        (previous->second.view != view || previous->second.kind != kind)) {
      if (highlight_ == id) Highlight(0);
      if (id_ == id) Finish(false);
    }
    regions_[id] = {view, kind, coordinates[0], coordinates[1], coordinates[2],
                    coordinates[3]};
    return true;
  }

  int64_t Target(GtkWidget* widget, GdkDragContext* context, gint x,
                 gint y) const {
    if (context_ || query_ || !gtk_widget_is_drawable(widget) ||
        !(gdk_drag_context_get_actions(context) & GDK_ACTION_COPY) ||
        gtk_drag_dest_find_target(widget, context, nullptr) != uri_list_)
      return 0;
    const auto view = fl_view_get_id(FL_VIEW(widget));
    for (auto it = regions_.rbegin(); it != regions_.rend(); ++it) {
      if (it->second.view == view && it->second.Contains(x, y)) return it->first;
    }
    return 0;
  }

  void Highlight(int64_t id) {
    if (!channel_ || highlight_ == id) return;
    highlight_ = id;
    g_autoptr(FlValue) values = fl_value_new_list();
    if (id) fl_value_append_take(values, fl_value_new_int(id));
    fl_method_channel_invoke_method(channel_, "highlights", values, nullptr,
                                    nullptr, nullptr);
  }

  static gboolean Expire(gpointer data) {
    auto& self = *static_cast<FileDrop*>(data);
    self.timeout_ = 0;
    self.Finish(false);
    return G_SOURCE_REMOVE;
  }

  static void Metadata(GObject* source, GAsyncResult* result, gpointer data) {
    std::unique_ptr<std::weak_ptr<FileDrop>> callback(
        static_cast<std::weak_ptr<FileDrop>*>(data));
    g_autoptr(GFileInfo) info =
        g_file_query_info_finish(G_FILE(source), result, nullptr);
    auto self = callback->lock();
    if (!self) return;
    g_clear_object(&self->query_);
    if (!self->context_) return;
    const auto type =
        info ? g_file_info_get_file_type(info) : G_FILE_TYPE_UNKNOWN;
    const bool directory = type == G_FILE_TYPE_DIRECTORY;
    const auto region = self->regions_.find(self->id_);
    const bool accepted = self->channel_ &&
                          gtk_widget_is_drawable(self->widget_) &&
                          (directory || type == G_FILE_TYPE_REGULAR) &&
                          region != self->regions_.end() &&
                          region->second.view == fl_view_get_id(FL_VIEW(self->widget_)) &&
                          region->second.Contains(self->x_, self->y_) &&
                          file_drop::Accepts(region->second.kind, self->path_,
                                             directory, '/');
    if (accepted) {
      g_autoptr(FlValue) values = fl_value_new_map();
      fl_value_set_string_take(values, "id", fl_value_new_int(self->id_));
      fl_value_set_string_take(values, "path",
                               fl_value_new_string(self->path_.c_str()));
      fl_value_set_string_take(values, "directory",
                               fl_value_new_bool(directory));
      fl_method_channel_invoke_method(self->channel_, "drop", values, nullptr,
                                      nullptr, nullptr);
    }
    self->Finish(accepted);
  }

  void Finish(bool accepted) {
    if (timeout_) g_source_remove(timeout_);
    timeout_ = 0;
    if (query_) g_cancellable_cancel(query_);
    if (context_) {
      g_autoptr(GdkDragContext) drop = g_steal_pointer(&context_);
      gtk_drag_finish(drop, accepted, FALSE, time_);
    }
    path_.clear();
    widget_ = nullptr;
    id_ = 0;
  }

  GtkWidget* widget_ = nullptr;
  FlMethodChannel* channel_ = nullptr;
  const GdkAtom uri_list_ = gdk_atom_intern_static_string("text/uri-list");
  std::map<int64_t, Region> regions_;
  GdkDragContext* context_ = nullptr;
  GCancellable* query_ = nullptr;
  std::string path_;
  int64_t id_ = 0, highlight_ = 0;
  gint x_ = 0, y_ = 0;
  guint time_ = 0, timeout_ = 0;
};

}  // namespace

void register_file_drop(FlView* view) {
  using Owner = std::shared_ptr<FileDrop>;
  auto* owner = new Owner(std::make_shared<FileDrop>(view));
  g_object_set_data_full(G_OBJECT(view), kFileDrop, owner,
                         [](gpointer data) { delete static_cast<Owner*>(data); });
  attach_file_drop(view, view);
}

void attach_file_drop(FlView* main, FlView* view) {
  auto* owner = static_cast<std::shared_ptr<FileDrop>*>(
      g_object_get_data(G_OBJECT(main), kFileDrop));
  auto* widget = GTK_WIDGET(view);
  if (view != main) {
    using Owner = std::shared_ptr<FileDrop>;
    g_object_set_data_full(G_OBJECT(view), "ekdys-file-drop-owner", new Owner(*owner),
                           [](gpointer data) { delete static_cast<Owner*>(data); });
  }
  gchar target_name[] = "text/uri-list";
  GtkTargetEntry target{target_name, 0, 0};
  gtk_drag_dest_set(widget, static_cast<GtkDestDefaults>(0), &target, 1,
                    GDK_ACTION_COPY);
  g_signal_connect(widget, "drag-motion", G_CALLBACK(FileDrop::Motion),
                   owner->get());
  g_signal_connect(widget, "drag-leave", G_CALLBACK(FileDrop::Leave),
                   owner->get());
  g_signal_connect(widget, "drag-drop", G_CALLBACK(FileDrop::Drop),
                   owner->get());
  g_signal_connect(widget, "drag-data-received", G_CALLBACK(FileDrop::Received),
                   owner->get());
  g_signal_connect(widget, "destroy",
                   G_CALLBACK(+[](GtkWidget* source, gpointer data) {
                     auto* drop = static_cast<FileDrop*>(data);
                     drop->Detach(source);
                     if (g_object_get_data(G_OBJECT(source), kFileDrop)) drop->Close();
                   }),
                   owner->get());
}
