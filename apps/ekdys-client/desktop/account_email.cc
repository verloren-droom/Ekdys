#include "account_worker.h"

#include "account_ffi.h"

#include <algorithm>
#include <utility>

namespace ekdys {
namespace {
using Clock = std::chrono::steady_clock;

void UppercaseAscii(char& c) {
  if (c >= 'a' && c <= 'z') c -= 'a' - 'A';
}
}  // namespace

bool AccountEmail::waiting() const {
  return page == Page::registration && !verifying() && mailbox == applicant &&
         status == "pending-approval";
}

const char* AccountEmail::Action() const {
  if (recovery()) return "recover";
  if (waiting()) return "query";
  if (approval_required && (mailbox != applicant || status != "approved")) return "apply";
  return "register";
}

const char* AccountEmail::Primary() const {
  if (!active()) return "submit";
  if (verifying()) return recovery() ? "confirm" : "register";
  if (waiting()) return "waitingApproval";
  return std::string_view(Action()) == "apply" ? "sendApplication" : "send";
}

void AccountEmail::Edit(std::string value) {
  const auto separator = value.find('@');
  if (separator != std::string::npos) {
    for (size_t i = separator + 1; i < value.size(); ++i) {
      if (value[i] >= 'A' && value[i] <= 'Z') value[i] += 'a' - 'A';
    }
  }
  if (value == mailbox) return;
  mailbox = std::move(value);
  Select(page);
}

void AccountEmail::Select(Page selected) {
  page = selected;
  notice.clear();
  if (!active()) return;
  if (!available) notice = "email-route-unavailable";
  else if (!recovery() && mailbox == applicant) notice = status;
  if (waiting()) poll = Clock::now() + std::chrono::seconds(poll_seconds);
}

void AccountEmail::Receive(std::string state) {
  const bool queried = waiting();
  expires = {};
  if (state == "completed") {
    notice = recovery() ? "recovered" : "created";
    if (!recovery()) {
      status.clear();
      applicant.clear();
    }
    page = Page::login;
    return;
  }
  if (state == "pending-approval" || state == "approved" || state == "rejected" ||
      state == "not-submitted") {
    applicant = mailbox;
    status = state;
  }
  if (state == "mail-not-configured") configured = false;
  if (state == "verification-ended") state = recovery() ? "recoveryEnded" : "registrationEnded";
  if (state == "account_email_unknown") state = recovery() ? "recoveryUnknown" : "registrationUnknown";
  if (state.empty()) {
    state = queried ? "approvalRetry" : recovery() ? "recoveryFailed" : "registrationFailed";
  }
  poll_seconds = queried && waiting() ? std::min(poll_seconds * 2, 60) : 8;
  poll = Clock::now() + std::chrono::seconds(poll_seconds);
  notice = std::move(state);
}

std::string AccountEmail::Countdown(std::string text) const {
  auto seconds = std::chrono::ceil<std::chrono::seconds>(expires - Clock::now()).count();
  if (seconds <= 0) return {};
  auto time = std::to_string(seconds / 60) + (seconds % 60 < 10 ? ":0" : ":") +
              std::to_string(seconds % 60);
  for (auto marker = text.find("{time}"); marker != std::string::npos;
       marker = text.find("{time}", marker + time.size())) {
    text.replace(marker, 6, time);
  }
  return text;
}

const std::string& AccountRequest::Text(const std::string& key) const {
  const auto found = email_labels.find(key);
  return found == email_labels.end() || (!email.active() && key == "invalidPassword")
      ? labels.at(key) : found->second;
}

AccountForm AccountRequest::Form() const {
  if (email.verifying()) {
    return {false, {email.recovery() ? "recoveryCode" : "registrationCode",
                    "newPassword", "repeatPassword"}, 0};
  }
  if (email.active()) return {true, {"mailbox"}, 0};
  if (method == "signIn") return {true, {"id", "password"}, account.empty() ? 0 : 1};
  return {false, {"currentPassword", "newPassword", "repeatPassword"}, 0};
}

const char* AccountRequest::Validate(std::string_view repeated) {
  if (email.active() && !email.verifying()) {
    if (!email.available) return "email-route-unavailable";
    if (!ekdys_email_valid(View(email.mailbox), false, false)) return "invalid";
    if (!email.recovery() && email.mailbox == email.applicant && email.status == "rejected") {
      return "rejected";
    }
    if (!email.configured && std::string_view(email.Primary()) == "send") return "mail-not-configured";
    return nullptr;
  }
  const auto fields = Form();
  const char* error = nullptr;
  if (email.recovery()) std::for_each(password.begin(), password.end(), UppercaseAscii);
  if (fields.public_first && !ekdys_account_valid(View(account), false)) {
    error = "invalidAccount";
  } else if (email.verifying() && !ekdys_email_valid(View(password), true, email.recovery())) {
    error = "invalid";
  } else if ((!email.verifying() && !ekdys_account_valid(View(password), true)) ||
             (!fields.public_first && !ekdys_account_valid(View(replacement), true))) {
    error = "invalidPassword";
  } else if (!fields.public_first && repeated != replacement) {
    error = "passwordMismatch";
  }
  if (error) ClearPasswords();
  return error;
}

}  // namespace ekdys
