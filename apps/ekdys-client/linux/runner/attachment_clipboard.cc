#include "attachment_clipboard.h"

#include <memory>
#include <vector>

#include "../../desktop/attachment_clipboard_data.h"

namespace {
using namespace attachment_clipboard;

constexpr char kAttachmentTarget[] = "application/x-ekdys-attachment-v1";
constexpr char kImageTarget[] = "image/png";
constexpr guint kReadTimeoutMs = 1500;
constexpr char kClipboardOffer[] = "ekdys-attachment-clipboard-offer";

struct Offer {
  explicit Offer(const Attachment& attachment)
      : bytes(EncodedSize(attachment)) {
    Encode(bytes.data(), attachment);
  }
  ~Offer() {
    volatile uint8_t* buffer = bytes.data();
    for (size_t index = 0; index < bytes.size(); ++index) buffer[index] = 0;
  }
  std::vector<uint8_t> bytes;
};

bool ValidName(const char* name, size_t size) {
  return size <= kNameLimit &&
         (size == 0 || g_utf8_validate(name, size, nullptr));
}

void SendOffer(GtkClipboard*, GtkSelectionData* selection, guint,
               gpointer owner) {
  auto* offer =
      static_cast<Offer*>(g_object_get_data(G_OBJECT(owner), kClipboardOffer));
  if (offer) {
    gtk_selection_data_set(selection, gtk_selection_data_get_target(selection),
                           8, offer->bytes.data(),
                           static_cast<gint>(offer->bytes.size()));
  }
}

void ReleaseOffer(GtkClipboard*, gpointer owner) {
  g_object_set_data(G_OBJECT(owner), kClipboardOffer, nullptr);
}

bool Copy(GtkClipboard* clipboard, GtkWindow* window, FlValue* arguments) {
  if (!arguments || fl_value_get_type(arguments) != FL_VALUE_TYPE_MAP ||
      fl_value_get_length(arguments) != 2)
    return false;
  auto* body = fl_value_lookup_string(arguments, "bytes");
  auto* label = fl_value_lookup_string(arguments, "name");
  if (!body || fl_value_get_type(body) != FL_VALUE_TYPE_UINT8_LIST || !label)
    return false;
  const auto count = fl_value_get_length(body);
  if (!count || count > kAttachmentLimit) return false;
  const char* name = nullptr;
  size_t name_size = 0;
  if (fl_value_get_type(label) == FL_VALUE_TYPE_STRING) {
    name = fl_value_get_string(label);
    name_size = std::strlen(name);
    if (!name_size || !ValidName(name, name_size)) return false;
  } else if (fl_value_get_type(label) != FL_VALUE_TYPE_NULL) {
    return false;
  }
  std::unique_ptr<Offer> offer(
      new Offer({fl_value_get_uint8_list(body), count, name, name_size}));
  GtkTargetEntry target{const_cast<char*>(kAttachmentTarget), 0, 0};
  if (!gtk_clipboard_set_with_owner(clipboard, &target, 1, SendOffer,
                                    ReleaseOffer, G_OBJECT(window)))
    return false;
  // The window owns one offer. Replacing it or losing selection clears the
  // bytes.
  g_object_set_data_full(
      G_OBJECT(window), kClipboardOffer, offer.release(),
      [](gpointer value) { delete static_cast<Offer*>(value); });
  return true;
}

class Clipboard : public std::enable_shared_from_this<Clipboard> {
 public:
  explicit Clipboard(GtkWindow* window) { g_weak_ref_init(&window_, window); }
  ~Clipboard() {
    Finish();
    g_weak_ref_clear(&window_);
  }

  GtkWindow* RefWindow() { return GTK_WINDOW(g_weak_ref_get(&window_)); }

  bool Handle(GtkWindow* window, FlMethodCall* call) {
    auto* args = fl_method_call_get_args(call);
    const char* method = fl_method_call_get_name(call);
    auto* clipboard = window ? gtk_widget_get_clipboard(GTK_WIDGET(window),
                                                        GDK_SELECTION_CLIPBOARD)
                             : nullptr;
    if (g_str_equal(method, "copyLocalAttachment")) {
      g_autoptr(FlValue) value = fl_value_new_bool(
          clipboard && Foreground(window) && Copy(clipboard, window, args));
      fl_method_call_respond_success(call, value, nullptr);
    } else if (g_str_equal(method, "pasteLocalAttachment") ||
               g_str_equal(method, "attachmentClipboardLimit")) {
      if (args && fl_value_get_type(args) != FL_VALUE_TYPE_NULL) {
        fl_method_call_respond_error(call, "local_attachment_invalid", nullptr,
                                     nullptr, nullptr);
      } else if (g_str_equal(method, "attachmentClipboardLimit")) {
        g_autoptr(FlValue) value =
            clipboard ? fl_value_new_int(kAttachmentLimit) : nullptr;
        fl_method_call_respond_success(call, value, nullptr);
      } else if (!clipboard || !Foreground(window) || pending_ ||
                 outstanding_ >= 2) {
        fl_method_call_respond_success(call, nullptr, nullptr);
      } else {
        pending_ = FL_METHOD_CALL(g_object_ref(call));
        deadline_ = g_get_monotonic_time() + 1000 * kReadTimeoutMs;
        timeout_ = g_timeout_add(kReadTimeoutMs, Expire, this);
        Request(clipboard, true);
      }
    } else {
      return false;
    }
    return true;
  }

  void Finish(FlValue* payload = nullptr, const char* error = nullptr) {
    if (!pending_) return;
    if (timeout_) g_source_remove(timeout_);
    timeout_ = 0;
    current_ = nullptr;
    g_autoptr(FlMethodCall) call = g_steal_pointer(&pending_);
    if (error)
      fl_method_call_respond_error(call, error, nullptr, nullptr, nullptr);
    else
      fl_method_call_respond_success(call, payload, nullptr);
  }

 private:
  struct Read {
    std::weak_ptr<Clipboard> owner;
    bool attachment;
  };

  static bool Foreground(GtkWindow* window) {
    return window && gtk_window_is_active(window) &&
           gtk_widget_get_visible(GTK_WIDGET(window));
  }

  static gboolean Expire(gpointer data) {
    auto* self = static_cast<Clipboard*>(data);
    self->timeout_ = 0;
    self->Finish();
    return G_SOURCE_REMOVE;
  }

  void Request(GtkClipboard* clipboard, bool attachment) {
    auto* read = new Read{shared_from_this(), attachment};
    current_ = read;
    ++outstanding_;
    gtk_clipboard_request_contents(
        clipboard,
        gdk_atom_intern_static_string(attachment ? kAttachmentTarget
                                                 : kImageTarget),
        Received, read);
  }

  static void Received(GtkClipboard* clipboard, GtkSelectionData* selection,
                       gpointer data) {
    std::unique_ptr<Read> read(static_cast<Read*>(data));
    auto self = read->owner.lock();
    if (!self) return;
    --self->outstanding_;
    if (self->current_ != read.get()) return;
    g_autoptr(GtkWindow) window = GTK_WINDOW(g_weak_ref_get(&self->window_));
    if (!Foreground(window) || g_get_monotonic_time() >= self->deadline_) {
      self->Finish();
      return;
    }
    const gint size = gtk_selection_data_get_length(selection);
    if (size < 0) {
      if (read->attachment)
        self->Request(clipboard, false);
      else
        self->Finish();
      return;
    }
    const auto* bytes = gtk_selection_data_get_data(selection);
    Attachment payload{bytes, static_cast<size_t>(size), nullptr, 0};
    if (!bytes || size == 0 || gtk_selection_data_get_format(selection) != 8 ||
        gtk_selection_data_get_target(selection) !=
            gtk_selection_data_get_data_type(selection) ||
        (read->attachment ? !Decode(bytes, size, payload) ||
                                !ValidName(payload.name, payload.name_size)
                          : payload.size > kImageLimit)) {
      self->Finish(nullptr, "local_attachment_invalid");
      return;
    }
    g_autoptr(FlValue) response = fl_value_new_map();
    fl_value_set_string_take(
        response, "bytes",
        fl_value_new_uint8_list(payload.bytes, payload.size));
    if (payload.name_size) {
      g_autofree gchar* name = g_strndup(payload.name, payload.name_size);
      fl_value_set_string_take(response, "name", fl_value_new_string(name));
    }
    self->Finish(response);
  }

  GWeakRef window_;
  FlMethodCall* pending_ = nullptr;
  const Read* current_ = nullptr;
  gint64 deadline_ = 0;
  guint timeout_ = 0;
  guint outstanding_ = 0;
};

using Owner = std::shared_ptr<Clipboard>;
struct ClientMethods {
  Owner clipboard;
  ClientMethodHandler fallback;
};

}  // namespace

void register_attachment_clipboard(FlMethodChannel* channel, GtkWindow* window,
                                   ClientMethodHandler fallback) {
  auto owner = std::make_shared<Clipboard>(window);
  g_signal_connect_data(
      window, "notify::is-active",
      G_CALLBACK(+[](GtkWindow* source, GParamSpec*, gpointer data) {
        if (!gtk_window_is_active(source))
          (*static_cast<Owner*>(data))->Finish();
      }),
      new Owner(owner),
      [](gpointer data, GClosure*) { delete static_cast<Owner*>(data); },
      static_cast<GConnectFlags>(0));
  g_signal_connect_data(
      window, "destroy", G_CALLBACK(+[](GtkWidget* source, gpointer data) {
        (*static_cast<Owner*>(data))->Finish();
        if (g_object_get_data(G_OBJECT(source), kClipboardOffer)) {
          auto* clipboard =
              gtk_widget_get_clipboard(source, GDK_SELECTION_CLIPBOARD);
          if (clipboard &&
              gtk_clipboard_get_owner(clipboard) == G_OBJECT(source))
            gtk_clipboard_clear(clipboard);
        }
      }),
      new Owner(owner),
      [](gpointer data, GClosure*) { delete static_cast<Owner*>(data); },
      static_cast<GConnectFlags>(0));
  fl_method_channel_set_method_call_handler(
      channel,
      [](FlMethodChannel*, FlMethodCall* call, gpointer data) {
        auto methods = *static_cast<ClientMethods*>(data);
        g_autoptr(GtkWindow) window = methods.clipboard->RefWindow();
        if (!methods.clipboard->Handle(window, call))
          methods.fallback(window, call);
      },
      new ClientMethods{owner, fallback},
      [](gpointer data) { delete static_cast<ClientMethods*>(data); });
}
