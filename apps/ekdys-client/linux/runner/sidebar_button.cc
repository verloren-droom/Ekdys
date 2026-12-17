#include "sidebar_button.h"

namespace {

gboolean draw_icon(GtkWidget* icon, cairo_t* cr, gpointer) {
  GdkRGBA color;
  gtk_style_context_get_color(gtk_widget_get_style_context(icon),
                              gtk_widget_get_state_flags(icon), &color);
  gdk_cairo_set_source_rgba(cr, &color);
  cairo_translate(cr, (gtk_widget_get_allocated_width(icon) - 18) / 2.,
                  (gtk_widget_get_allocated_height(icon) - 16) / 2.);
  cairo_set_line_width(cr, 1.5);
  cairo_set_line_cap(cr, CAIRO_LINE_CAP_ROUND);
  cairo_arc(cr, 14, 4, 3, -G_PI_2, 0);
  cairo_arc(cr, 14, 12, 3, 0, G_PI_2);
  cairo_arc(cr, 4, 12, 3, G_PI_2, G_PI);
  cairo_arc(cr, 4, 4, 3, G_PI, 3 * G_PI_2);
  cairo_close_path(cr);
  const bool hidden = g_object_get_data(G_OBJECT(icon), "collapsed") != nullptr;
  cairo_move_to(cr, hidden ? 4.5 : 6, hidden ? 5 : 1);
  cairo_line_to(cr, hidden ? 4.5 : 6, hidden ? 11 : 15);
  cairo_stroke(cr);
  return TRUE;
}

void update_button(FlMethodChannel*, FlMethodCall* call, gpointer data) {
  if (!g_str_equal(fl_method_call_get_name(call), "update")) {
    fl_method_call_respond_not_implemented(call, nullptr);
    return;
  }
  auto* button = GTK_WIDGET(data);
  auto* args = fl_method_call_get_args(call);
  if (!args || fl_value_get_type(args) == FL_VALUE_TYPE_NULL) {
    gtk_widget_hide(button);
  } else {
    const auto label = fl_value_get_string(fl_value_lookup_string(args, "label"));
    const bool hidden = fl_value_get_bool(fl_value_lookup_string(args, "hidden"));
    const bool enabled = fl_value_get_bool(fl_value_lookup_string(args, "enabled"));
    auto* icon = gtk_bin_get_child(GTK_BIN(button));
    g_object_set_data(G_OBJECT(icon), "collapsed", GINT_TO_POINTER(hidden));
    gtk_widget_set_tooltip_text(button, label);
    atk_object_set_name(gtk_widget_get_accessible(button), label);
    gtk_widget_set_sensitive(button, enabled);
    gtk_widget_show(button);
    gtk_widget_queue_draw(icon);
  }
  fl_method_call_respond_success(call, nullptr, nullptr);
}

void emit(gpointer data, const char* method) {
  fl_method_channel_invoke_method(FL_METHOD_CHANNEL(data), method, nullptr,
                                  nullptr, nullptr, nullptr);
}

void clicked(GtkButton*, gpointer data) { emit(data, "toggle"); }

gboolean crossed(GtkWidget*, GdkEventCrossing* event, gpointer data) {
  if (event->detail != GDK_NOTIFY_INFERIOR) {
    emit(data, event->type == GDK_ENTER_NOTIFY ? "enter" : "exit");
  }
  return FALSE;
}

}  // namespace

void register_sidebar_button(GtkWindow* window, FlView* view) {
  auto* header = gtk_header_bar_new();
  gtk_header_bar_set_show_close_button(GTK_HEADER_BAR(header), TRUE);
  gtk_header_bar_set_custom_title(GTK_HEADER_BAR(header), gtk_label_new(""));
  gtk_window_set_titlebar(window, header);
  auto* button = gtk_button_new();
  gtk_widget_set_no_show_all(button, TRUE);
  gtk_button_set_relief(GTK_BUTTON(button), GTK_RELIEF_NONE);
  auto* icon = gtk_drawing_area_new();
  gtk_widget_set_size_request(icon, 20, 18);
  g_signal_connect(icon, "draw", G_CALLBACK(draw_icon), nullptr);
  gtk_container_add(GTK_CONTAINER(button), icon);
  gtk_header_bar_pack_start(GTK_HEADER_BAR(header), button);
  gtk_widget_show(icon);
  gtk_widget_show(header);

  g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
  auto* channel = fl_method_channel_new(fl_engine_get_binary_messenger(fl_view_get_engine(view)),
                                        "app.ekdys/sidebar", FL_METHOD_CODEC(codec));
  fl_method_channel_set_method_call_handler(channel, update_button, button, nullptr);
  g_signal_connect(button, "clicked", G_CALLBACK(clicked), channel);
  g_signal_connect(button, "enter-notify-event", G_CALLBACK(crossed), channel);
  g_signal_connect(button, "leave-notify-event", G_CALLBACK(crossed), channel);
  g_object_set_data_full(G_OBJECT(button), "ekdys-sidebar", channel, [](gpointer data) {
    auto* channel = FL_METHOD_CHANNEL(data);
    fl_method_channel_set_method_call_handler(channel, nullptr, nullptr, nullptr);
    g_object_unref(channel);
  });
}
