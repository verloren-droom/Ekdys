#include "keyboard_presence.h"

namespace {

// GDK reports the keyboards available to this display session on X11 and Wayland.
class KeyboardPresence {
 public:
  explicit KeyboardPresence(FlView* view)
      : display_(GDK_DISPLAY(g_object_ref(gtk_widget_get_display(GTK_WIDGET(view))))) {
    g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
    channel_ = fl_event_channel_new(fl_engine_get_binary_messenger(fl_view_get_engine(view)),
                                    "app.ekdys/keyboard", FL_METHOD_CODEC(codec));
    fl_event_channel_set_stream_handlers(channel_, Listen, Cancel, this, nullptr);
  }

  ~KeyboardPresence() {
    Stop();
    fl_event_channel_set_stream_handlers(channel_, nullptr, nullptr, nullptr, nullptr);
    g_object_unref(channel_);
    g_object_unref(display_);
  }

 private:
  static FlMethodErrorResponse* Listen(FlEventChannel*, FlValue*, gpointer data) {
    auto* self = static_cast<KeyboardPresence*>(data);
    self->Stop();
    g_signal_connect_after(self->display_, "seat-added", G_CALLBACK(SeatsChanged), self);
    g_signal_connect_after(self->display_, "seat-removed", G_CALLBACK(SeatsChanged), self);
    self->WatchSeat();
    return nullptr;
  }

  static FlMethodErrorResponse* Cancel(FlEventChannel*, FlValue*, gpointer data) {
    static_cast<KeyboardPresence*>(data)->Stop();
    return nullptr;
  }

  static void SeatsChanged(GdkDisplay*, GdkSeat*, gpointer data) {
    static_cast<KeyboardPresence*>(data)->WatchSeat();
  }

  static void DevicesChanged(GdkSeat*, GdkDevice*, gpointer data) {
    static_cast<KeyboardPresence*>(data)->Publish();
  }

  void WatchSeat() {
    DropSeat();
    seat_ = gdk_display_get_default_seat(display_);
    if (seat_) {
      g_object_ref(seat_);
      g_signal_connect_after(seat_, "device-added", G_CALLBACK(DevicesChanged), this);
      g_signal_connect_after(seat_, "device-removed", G_CALLBACK(DevicesChanged), this);
    }
    Publish();
  }

  void Publish() {
    GList* keyboards = seat_ ? gdk_seat_get_slaves(seat_, GDK_SEAT_CAPABILITY_KEYBOARD) : nullptr;
    g_autoptr(FlValue) present = fl_value_new_bool(keyboards != nullptr);
    g_list_free(keyboards);
    fl_event_channel_send(channel_, present, nullptr, nullptr);
  }

  void DropSeat() {
    if (seat_) g_signal_handlers_disconnect_by_data(seat_, this);
    g_clear_object(&seat_);
  }

  void Stop() {
    g_signal_handlers_disconnect_by_data(display_, this);
    DropSeat();
  }

  GdkDisplay* display_;
  FlEventChannel* channel_;
  GdkSeat* seat_ = nullptr;
};

}  // namespace

void register_keyboard_presence(FlView* view) {
  g_object_set_data_full(G_OBJECT(view), "ekdys-keyboard", new KeyboardPresence(view),
                         [](gpointer data) { delete static_cast<KeyboardPresence*>(data); });
}
