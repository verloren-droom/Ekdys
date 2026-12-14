#include "account_window.h"

#include "../../desktop/account_controller.h"
#include "../../desktop/account_ffi.h"

#include <memory>
#include <utility>

namespace {
using ekdys::AccountController;
using ekdys::AccountReply;
using ekdys::AccountRequest;

AccountController::Respond Response(FlMethodCall* call) {
  auto retained = std::shared_ptr<FlMethodCall>(FL_METHOD_CALL(g_object_ref(call)), g_object_unref);
  return [retained](const AccountReply& reply) {
    auto* call = retained.get();
    if (!reply.error.empty()) {
      fl_method_call_respond_error(call, reply.error.c_str(), nullptr, nullptr, nullptr);
      return;
    }
    g_autoptr(FlValue) value = nullptr;
    if (!reply.json.empty()) {
      auto* json = fl_value_new_string(reply.json.c_str());
      if (g_str_equal(fl_method_call_get_name(call), "profile")) {
        value = fl_value_new_list();
        fl_value_append_take(value, json);
        fl_value_append_take(value, reply.pixels.empty() ? fl_value_new_null() :
            fl_value_new_uint8_list(reply.pixels.data(), reply.pixels.size()));
      } else {
        value = json;
      }
    }
    fl_method_call_respond_success(call, value, nullptr);
  };
}

void ReadFields(FlValue* fields, AccountRequest& request) {
  if (!fields || fl_value_get_type(fields) != FL_VALUE_TYPE_MAP) return;
  for (size_t i = 0; i < fl_value_get_length(fields); ++i) {
    auto* key = fl_value_get_map_key(fields, i);
    auto* value = fl_value_get_map_value(fields, i);
    if (fl_value_get_type(key) != FL_VALUE_TYPE_STRING) continue;
    const std::string name = fl_value_get_string(key);
    const auto type = fl_value_get_type(value);
    if (type == FL_VALUE_TYPE_STRING) {
      request.labels.emplace(name, fl_value_get_string(value));
    } else if (name == "attempt" && type == FL_VALUE_TYPE_INT) {
      request.attempt = fl_value_get_int(value);
    } else if (name == "switchFrom" && type == FL_VALUE_TYPE_INT) {
      request.switch_from = fl_value_get_int(value);
    } else if (name == "pixels" && type == FL_VALUE_TYPE_UINT8_LIST) {
      const auto* bytes = fl_value_get_uint8_list(value);
      if (fl_value_get_length(value)) request.pixels.assign(bytes, bytes + fl_value_get_length(value));
    }
  }
}

class AccountWindow {
 public:
  AccountWindow(GtkWindow* window, FlBinaryMessenger* messenger) : window_(window) {
    g_autoptr(FlStandardMethodCodec) codec = fl_standard_method_codec_new();
    channel_ = fl_method_channel_new(messenger, "app.ekdys/account", FL_METHOD_CODEC(codec));
    fl_method_channel_set_method_call_handler(channel_,
        [](FlMethodChannel*, FlMethodCall* call, gpointer data) {
          static_cast<AccountWindow*>(data)->Handle(call);
        }, this, nullptr);
  }

  ~AccountWindow() {
    fl_method_channel_set_method_call_handler(channel_, nullptr, nullptr, nullptr);
    CloseForm();
    controller_.reset();
    g_object_unref(channel_);
  }

 private:
  void Handle(FlMethodCall* call) {
    const std::string method = fl_method_call_get_name(call);
    if (method == "capabilities") {
      g_autoptr(FlValue) values = fl_value_new_list();
      if (ekdys::AccountInputProtected()) {
        fl_value_append_take(values, fl_value_new_string("ordinarySignIn"));
        fl_value_append_take(values, fl_value_new_string("jsonPayloads"));
      }
      fl_method_call_respond_success(call, values, nullptr);
      return;
    }
    if (!ekdys::AccountInputProtected()) {
      fl_method_call_respond_error(call, "account_connection_failed", nullptr, nullptr, nullptr);
      return;
    }
    if (!controller_) {
      // Posted notifications never extend the lifetime of a closed window.
      auto target = std::make_shared<std::weak_ptr<AccountController>>();
      controller_ = std::make_shared<AccountController>([target] {
        g_idle_add_full(G_PRIORITY_DEFAULT, [](gpointer data) -> gboolean {
          if (auto owner = static_cast<std::weak_ptr<AccountController>*>(data)->lock()) owner->Receive();
          return G_SOURCE_REMOVE;
        }, new std::weak_ptr<AccountController>(*target),
        [](gpointer data) { delete static_cast<std::weak_ptr<AccountController>*>(data); });
      }, [this](const char* name, int64_t attempt, const std::string& id) {
        g_autoptr(FlValue) value = id.empty() ? fl_value_new_int(attempt) : fl_value_new_map();
        if (!id.empty()) {
          fl_value_set_string_take(value, "attempt", fl_value_new_int(attempt));
          fl_value_set_string_take(value, "id", fl_value_new_string(id.c_str()));
        }
        fl_method_channel_invoke_method(channel_, name, value, nullptr, nullptr, nullptr);
      }, [this] { ShowForm(); });
      *target = controller_;
    }
    if (method == "cancel") {
      CloseForm();
      controller_->Cancel(Response(call));
      return;
    }
    auto request = std::make_unique<AccountRequest>();
    request->method = method;
    ReadFields(fl_method_call_get_args(call), *request);
    controller_->Begin(std::move(request), Response(call));
  }

  void Mask(GtkEntry* field, bool hidden) {
    const auto& labels = controller_->form().labels;
    gtk_entry_set_visibility(field, !hidden);
    gtk_entry_set_icon_from_icon_name(field, GTK_ENTRY_ICON_SECONDARY,
        hidden ? "view-reveal-symbolic" : "view-conceal-symbolic");
    gtk_entry_set_icon_tooltip_text(field, GTK_ENTRY_ICON_SECONDARY,
        labels.at(hidden ? "showInput" : "hideInput").c_str());
  }

  GtkEntry* AddField(GtkWidget* content, const char* name, bool secret) {
    const auto& text = controller_->form().labels.at(name);
    auto* label = gtk_label_new(text.c_str());
    gtk_label_set_xalign(GTK_LABEL(label), 0);
    gtk_box_pack_start(GTK_BOX(content), label, FALSE, FALSE, 0);
    auto* input = GTK_ENTRY(gtk_entry_new());
    gtk_label_set_mnemonic_widget(GTK_LABEL(label), GTK_WIDGET(input));
    gtk_entry_set_activates_default(input, TRUE);
    gtk_entry_set_max_length(input, secret ? 65 : 255);
    if (secret) {
      gtk_entry_set_input_purpose(input, GTK_INPUT_PURPOSE_PASSWORD);
      gtk_entry_set_input_hints(input, static_cast<GtkInputHints>(GTK_INPUT_HINT_NO_SPELLCHECK | GTK_INPUT_HINT_NO_EMOJI));
      Mask(input, true);
      g_signal_connect(input, "icon-press", G_CALLBACK(+[](
          GtkEntry* field, GtkEntryIconPosition, GdkEvent*, gpointer data) {
        static_cast<AccountWindow*>(data)->Mask(field, gtk_entry_get_visibility(field));
      }), this);
    }
    gtk_box_pack_start(GTK_BOX(content), GTK_WIDGET(input), FALSE, FALSE, 0);
    return input;
  }

  void ShowForm() {
    const auto& form = controller_->form();
    const auto& labels = form.labels;
    dialog_ = gtk_dialog_new_with_buttons(labels.at("title").c_str(), window_, GTK_DIALOG_MODAL,
        labels.at("cancel").c_str(), GTK_RESPONSE_CANCEL,
        labels.at("submit").c_str(), GTK_RESPONSE_OK, nullptr);
    gtk_window_set_resizable(GTK_WINDOW(dialog_), FALSE);
    gtk_dialog_set_default_response(GTK_DIALOG(dialog_), GTK_RESPONSE_OK);
    auto* content = gtk_dialog_get_content_area(GTK_DIALOG(dialog_));
    gtk_box_set_spacing(GTK_BOX(content), 8);
    gtk_container_set_border_width(GTK_CONTAINER(content), 24);
    gtk_widget_set_size_request(content, 365 + 48, -1);
    if (form.method == "signIn") {
      auto* origin = gtk_label_new(form.origin.c_str());
      gtk_label_set_line_wrap(GTK_LABEL(origin), TRUE);
      gtk_label_set_line_wrap_mode(GTK_LABEL(origin), PANGO_WRAP_CHAR);
      gtk_label_set_max_width_chars(GTK_LABEL(origin), 42);
      gtk_box_pack_start(GTK_BOX(content), origin, FALSE, FALSE, 0);
      account_ = AddField(content, "id", false);
      gtk_entry_set_text(account_, form.account.c_str());
      current_ = AddField(content, "password", true);
    } else {
      current_ = AddField(content, "currentPassword", true);
      replacement_ = AddField(content, "newPassword", true);
      repeated_ = AddField(content, "repeatPassword", true);
    }
    message_ = GTK_LABEL(gtk_label_new(account_ ? "" : labels.at("invalidPassword").c_str()));
    gtk_label_set_line_wrap(message_, TRUE);
    gtk_label_set_max_width_chars(message_, 42);
    gtk_box_pack_start(GTK_BOX(content), GTK_WIDGET(message_), FALSE, FALSE, 0);
    g_signal_connect(dialog_, "focus-out-event", G_CALLBACK(+[](
        GtkWidget*, GdkEventFocus*, gpointer data) -> gboolean {
      auto* self = static_cast<AccountWindow*>(data);
      self->Mask(self->current_, true);
      if (self->replacement_) self->Mask(self->replacement_, true);
      if (self->repeated_) self->Mask(self->repeated_, true);
      return FALSE;
    }), this);
    g_signal_connect(dialog_, "response", G_CALLBACK(+[](GtkDialog*, int response, gpointer data) {
      static_cast<AccountWindow*>(data)->Respond(response == GTK_RESPONSE_OK);
    }), this);
    gtk_widget_show_all(dialog_);
    gtk_widget_grab_focus(GTK_WIDGET(account_ && form.account.empty() ? account_ : current_));
  }

  void Respond(bool submit) {
    if (submit) {
      auto& form = controller_->form();
      if (account_) form.account = gtk_entry_get_text(account_);
      form.password = gtk_entry_get_text(current_);
      if (replacement_) form.replacement = gtk_entry_get_text(replacement_);
      if (const auto* error = form.Validate(repeated_ ? gtk_entry_get_text(repeated_) : "")) {
        form.ClearPasswords();
        gtk_label_set_text(message_, form.labels.at(error).c_str());
        return;
      }
    }
    CloseForm();
    if (submit) controller_->Submit();
    else controller_->Dismiss();
  }

  void CloseForm() {
    if (!dialog_) return;
    g_signal_handlers_disconnect_by_data(dialog_, this);
    for (auto* field : {current_, replacement_, repeated_}) {
      if (field) gtk_entry_set_text(field, "");
    }
    gtk_widget_destroy(dialog_);
    dialog_ = nullptr;
    account_ = current_ = replacement_ = repeated_ = nullptr;
  }

  GtkWindow* window_;
  FlMethodChannel* channel_;
  std::shared_ptr<AccountController> controller_;
  GtkWidget* dialog_ = nullptr;
  GtkEntry *account_ = nullptr, *current_ = nullptr, *replacement_ = nullptr, *repeated_ = nullptr;
  GtkLabel* message_ = nullptr;
};
}  // namespace

void register_account_window(GtkWindow* window, FlBinaryMessenger* messenger) {
  g_signal_connect(window, "destroy", G_CALLBACK(+[](GtkWidget*, gpointer data) {
    delete static_cast<AccountWindow*>(data);
  }), new AccountWindow(window, messenger));
}
