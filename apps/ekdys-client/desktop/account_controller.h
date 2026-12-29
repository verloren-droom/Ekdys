#ifndef EKDYS_DESKTOP_ACCOUNT_CONTROLLER_H_
#define EKDYS_DESKTOP_ACCOUNT_CONTROLLER_H_

#include "account_worker.h"

#include <utility>

namespace ekdys {

inline constexpr const char* kAccountCapabilities[] = {
    "ordinarySignIn", "jsonPayloads", "accountWorkspace", "administratorSignIn", "accountEmail",
    "traySync"};

// Only the UI thread touches platform callbacks or a form. The worker signals
// the window without retaining a Flutter reply or calling into the engine.
class AccountController {
 public:
  using Respond = std::function<void(const AccountReply&)>;
  using Event = std::function<void(const char*, int64_t, const std::string&)>;

  AccountController(std::function<void()> notify, Event event, std::function<void()> show_form)
      : event_(std::move(event)), show_form_(std::move(show_form)), worker_(std::move(notify)) {}

  void Begin(std::unique_ptr<AccountRequest> request, Respond respond) {
    if (pending_ || cancelling_ || !request->Prepare()) {
      AccountReply failure;
      failure.error = "account_connection_failed";
      respond(failure);
      return;
    }
    pending_ = std::move(respond);
    form_ = std::move(request);
    if ((form_->method == "signIn" && form_->restore_user.empty()) ||
        form_->method == "changePassword") return show_form_();
    Submit();
  }

  AccountRequest& form() const { return *form_; }

  void Submit() {
    if (form_->method == "signIn" && form_->restore_user.empty() && !form_->email.active()) {
      event_("accountSubmitted", form_->attempt, form_->account);
    }
    if (!worker_.Submit(std::move(form_))) {
      AccountReply failure;
      failure.error = "account_connection_failed";
      Complete(failure);
    }
  }

  void Dismiss() {
    if (form_ && form_->email.verifying()) {
      form_->method = "dismissEmail";
      return Submit();
    }
    form_.reset();
    Complete({});
  }

  void Cancel(Respond respond) {
    if (cancelling_) {
      AccountReply failure;
      failure.error = "account_connection_failed";
      respond(failure);
      return;
    }
    cancelling_ = std::move(respond);
    form_.reset();
    worker_.Cancel();
  }

  void Receive() {
    auto reply = worker_.Take();
    if (reply.cancelled) {
      Complete({});
      if (cancelling_) std::exchange(cancelling_, {})({});
      return;
    }
    if (reply.storage_unavailable) event_("sessionStorageUnavailable", reply.storage_unavailable, {});
    if (reply.ended) event_("ended", reply.ended, {});
    if (reply.form) {
      form_ = std::move(reply.form);
      return show_form_();
    }
    if (reply.completed) Complete(reply);
  }

 private:
  void Complete(const AccountReply& reply) {
    if (pending_) std::exchange(pending_, {})(reply);
  }

  Event event_;
  std::function<void()> show_form_;
  Respond pending_, cancelling_;
  std::unique_ptr<AccountRequest> form_;
  AccountWorker worker_;
};

}  // namespace ekdys
#endif  // EKDYS_DESKTOP_ACCOUNT_CONTROLLER_H_
