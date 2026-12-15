#include "account_window.h"
#include "workspace_windows.h"

#include "../../desktop/account_controller.h"
#include "../../desktop/account_ffi.h"

#include <memory>
#include <utility>

namespace {
using ekdys::AccountController;
using ekdys::AccountEmail;
using ekdys::AccountForm;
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
    } else if (name == "emailLabels" && type == FL_VALUE_TYPE_MAP) {
      for (size_t j = 0; j < fl_value_get_length(value); ++j) {
        auto* label = fl_value_get_map_key(value, j);
        auto* text = fl_value_get_map_value(value, j);
        if (fl_value_get_type(label) == FL_VALUE_TYPE_STRING &&
            fl_value_get_type(text) == FL_VALUE_TYPE_STRING) {
          request.email_labels.emplace(fl_value_get_string(label), fl_value_get_string(text));
        }
      }
    } else if (name == "mailConfigured" && type == FL_VALUE_TYPE_BOOL) {
      request.email.available = true;
      request.email.configured = fl_value_get_bool(value);
    } else if (name == "approvalRequired" && type == FL_VALUE_TYPE_BOOL) {
      request.email.approval_required = fl_value_get_bool(value);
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
        for (const auto* capability : ekdys::kAccountCapabilities) {
          fl_value_append_take(values, fl_value_new_string(capability));
        }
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
    const auto& text = controller_->form().Text(name);
    auto* label = gtk_label_new(text.c_str());
    gtk_label_set_xalign(GTK_LABEL(label), 0);
    gtk_box_pack_start(GTK_BOX(content), label, FALSE, FALSE, 0);
    auto* input = GTK_ENTRY(gtk_entry_new());
    gtk_label_set_mnemonic_widget(GTK_LABEL(label), GTK_WIDGET(input));
    gtk_entry_set_activates_default(input, TRUE);
    gtk_entry_set_max_length(input, secret ? AccountForm::kPasswordLimit : AccountForm::kNameLimit);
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

  void AddTabs(GtkWidget* content) {
    const auto& form = controller_->form();
    auto* tabs = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 0);
    gtk_box_set_homogeneous(GTK_BOX(tabs), TRUE);
    gtk_style_context_add_class(gtk_widget_get_style_context(tabs), GTK_STYLE_CLASS_LINKED);
    for (int i = 0; i < 3; ++i) {
      auto* tab = gtk_toggle_button_new_with_label(form.Text(AccountEmail::tabs[i]).c_str());
      gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(tab), static_cast<int>(form.email.page) == i);
      gtk_widget_set_sensitive(tab, !form.email.verifying());
      g_object_set_data(G_OBJECT(tab), "page", GINT_TO_POINTER(i));
      g_signal_connect(tab, "clicked", G_CALLBACK(+[](GtkButton* button, gpointer data) {
        auto* self = static_cast<AccountWindow*>(data);
        const auto index = GPOINTER_TO_INT(g_object_get_data(G_OBJECT(button), "page"));
        auto& request = self->controller_->form();
        auto page = static_cast<AccountEmail::Page>(index);
        if (page == request.email.page) {
          gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(button), TRUE);
          return;
        }
        if (!request.email.active()) request.account = gtk_entry_get_text(self->inputs_[0]);
        request.email.Select(page);
        self->ShowForm();
      }), this);
      gtk_box_pack_start(GTK_BOX(tabs), tab, TRUE, TRUE, 0);
    }
    gtk_box_pack_start(GTK_BOX(content), tabs, FALSE, FALSE, 0);
  }

  void UpdateEmail() {
    const auto& form = controller_->form();
    const auto& email = form.email;
    auto* primary = gtk_dialog_get_widget_for_response(GTK_DIALOG(dialog_), GTK_RESPONSE_OK);
    gtk_button_set_label(GTK_BUTTON(primary), form.Text(email.Primary()).c_str());
    gtk_widget_set_sensitive(primary, email.can_submit());
    gtk_label_set_text(message_, email.notice.empty() ? "" : form.Text(email.notice).c_str());
    if (timer_) g_source_remove(std::exchange(timer_, 0));
    if (email.verifying() || email.waiting()) {
      timer_ = g_timeout_add(1000, [](gpointer data) -> gboolean {
        auto* self = static_cast<AccountWindow*>(data);
        const auto& form = self->controller_->form();
        if (form.email.due(gtk_window_is_active(GTK_WINDOW(self->dialog_)))) {
          self->timer_ = 0;
          self->SubmitEmail();
          return G_SOURCE_REMOVE;
        }
        if (form.email.verifying()) {
          gtk_label_set_text(self->countdown_, form.email.Countdown(form.Text("codeExpires")).c_str());
        }
        return G_SOURCE_CONTINUE;
      }, this);
    }
  }

  void ShowForm() {
    const auto& form = controller_->form();
    const auto& labels = form.labels;
    if (dialog_) {
      ClearForm();
      gtk_widget_destroy(content_);
      gtk_widget_set_sensitive(dialog_, TRUE);
    } else {
      auto* parent = active_client_window(window_);
      dialog_ = gtk_dialog_new_with_buttons(labels.at("title").c_str(),
          parent ? parent : window_, GTK_DIALOG_MODAL,
          labels.at("cancel").c_str(), GTK_RESPONSE_CANCEL,
          labels.at("submit").c_str(), GTK_RESPONSE_OK, nullptr);
      gtk_window_set_resizable(GTK_WINDOW(dialog_), FALSE);
      gtk_dialog_set_default_response(GTK_DIALOG(dialog_), GTK_RESPONSE_OK);
    }
    auto* content = content_ = gtk_box_new(GTK_ORIENTATION_VERTICAL, 8);
    gtk_box_pack_start(GTK_BOX(gtk_dialog_get_content_area(GTK_DIALOG(dialog_))), content, TRUE, TRUE, 0);
    gtk_container_set_border_width(GTK_CONTAINER(content), 24);
    gtk_widget_set_size_request(content, 365 + 48, -1);
    const auto fields = form.Form();
    if (form.method == "signIn") {
      auto* origin = gtk_label_new(form.origin.c_str());
      gtk_label_set_line_wrap(GTK_LABEL(origin), TRUE);
      gtk_label_set_line_wrap_mode(GTK_LABEL(origin), PANGO_WRAP_CHAR);
      gtk_label_set_max_width_chars(GTK_LABEL(origin), 42);
      gtk_box_pack_start(GTK_BOX(content), origin, FALSE, FALSE, 0);
      if (form.email.enabled) AddTabs(content);
    }
    for (int i = 0; i < fields.size(); ++i) {
      inputs_[i] = AddField(content, fields.labels[i], fields.secret(i));
    }
    if (fields.public_first) {
      gtk_entry_set_text(inputs_[0], form.email.active() ? form.email.mailbox.c_str() : form.account.c_str());
      if (form.email.active()) {
        gtk_entry_set_input_purpose(inputs_[0], GTK_INPUT_PURPOSE_EMAIL);
        g_signal_connect(inputs_[0], "changed", G_CALLBACK(+[](GtkEntry* entry, gpointer data) {
          auto* self = static_cast<AccountWindow*>(data);
          self->controller_->form().email.Edit(gtk_entry_get_text(entry));
          self->UpdateEmail();
        }), this);
      }
    }
    if (form.email.verifying()) {
      countdown_ = GTK_LABEL(gtk_label_new(form.email.Countdown(form.Text("codeExpires")).c_str()));
      gtk_box_pack_start(GTK_BOX(content), GTK_WIDGET(countdown_), FALSE, FALSE, 0);
    }
    message_ = GTK_LABEL(gtk_label_new(form.method == "changePassword" ? labels.at("invalidPassword").c_str() : ""));
    gtk_label_set_line_wrap(message_, TRUE);
    gtk_label_set_max_width_chars(message_, 42);
    gtk_box_pack_start(GTK_BOX(content), GTK_WIDGET(message_), FALSE, FALSE, 0);
    if (form.email.enabled) UpdateEmail();
    g_signal_connect(dialog_, "focus-out-event", G_CALLBACK(+[](
        GtkWidget*, GdkEventFocus*, gpointer data) -> gboolean {
      auto* self = static_cast<AccountWindow*>(data);
      const auto fields = self->controller_->form().Form();
      for (int i = 0; i < fields.size(); ++i) {
        if (fields.secret(i)) self->Mask(self->inputs_[i], true);
      }
      return FALSE;
    }), this);
    g_signal_connect(dialog_, "response", G_CALLBACK(+[](GtkDialog*, int response, gpointer data) {
      static_cast<AccountWindow*>(data)->Respond(response == GTK_RESPONSE_OK);
    }), this);
    gtk_widget_show_all(dialog_);
    gtk_widget_grab_focus(GTK_WIDGET(inputs_[fields.focus]));
  }

  void Respond(bool submit) {
    if (submit) {
      auto& form = controller_->form();
      if (!form.email.can_submit()) return;
      const auto fields = form.Form();
      if (fields.size() == 2) form.account = gtk_entry_get_text(inputs_[0]);
      if (fields.size() > 1) form.password = gtk_entry_get_text(inputs_[fields.public_first ? 1 : 0]);
      if (!fields.public_first) form.replacement = gtk_entry_get_text(inputs_[1]);
      if (const auto* error = form.Validate(fields.public_first ? "" : gtk_entry_get_text(inputs_[2]))) {
        gtk_label_set_text(message_, form.Text(error).c_str());
        return;
      }
    }
    if (submit && controller_->form().email.active()) return SubmitEmail();
    CloseForm();
    if (submit) controller_->Submit();
    else controller_->Dismiss();
  }

  void SubmitEmail() {
    ClearForm();
    gtk_widget_set_sensitive(dialog_, FALSE);
    controller_->Submit();
  }

  void ClearForm() {
    if (timer_) g_source_remove(std::exchange(timer_, 0));
    g_signal_handlers_disconnect_by_data(dialog_, this);
    for (auto* field : inputs_) {
      if (field) {
        g_signal_handlers_disconnect_by_data(field, this);
        gtk_entry_set_text(field, "");
      }
    }
    inputs_.fill(nullptr);
  }

  void CloseForm() {
    if (!dialog_) return;
    ClearForm();
    gtk_widget_destroy(dialog_);
    dialog_ = nullptr;
    content_ = nullptr;
  }

  GtkWindow* window_;
  FlMethodChannel* channel_;
  std::shared_ptr<AccountController> controller_;
  GtkWidget* dialog_ = nullptr;
  GtkWidget* content_ = nullptr;
  std::array<GtkEntry*, 3> inputs_{};
  GtkLabel* message_ = nullptr;
  GtkLabel* countdown_ = nullptr;
  guint timer_ = 0;
};
}  // namespace

void register_account_window(GtkWindow* window, FlBinaryMessenger* messenger) {
  g_signal_connect(window, "destroy", G_CALLBACK(+[](GtkWidget*, gpointer data) {
    delete static_cast<AccountWindow*>(data);
  }), new AccountWindow(window, messenger));
}
