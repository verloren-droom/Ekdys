// Exercise the same serial worker, Rust frontend and installed CLI used by the
// window. The synthetic TLS peer owns the other end. Never touch an OS keyring.
#include "account_controller.h"
#include "account_ffi.h"
#include "saved_account.h"

#include <iostream>
#include <iterator>
#include <utility>

namespace {
using namespace ekdys;
constexpr char kUser[] = "user:07070707070707070707070707070707";
bool removed = false;
std::vector<std::string> writes;

bool CheckForms() {
  AccountRequest login;
  login.method = "signIn";
  login.attempt = 1;
  login.labels = {{"title", "Login"}, {"submit", "Submit"}, {"cancel", "Cancel"},
                  {"showInput", "Show"}, {"hideInput", "Hide"}, {"invalidPassword", "Invalid"},
                  {"id", "Account"}, {"password", "Password"}, {"invalidAccount", "Invalid"},
                  {"origin", std::string(267, 'a')}, {"publicProfile", "{}"},
                  {"connectionSha256", std::string(64, 'a')}, {"pluginLibrary", "test library"}};
  if (!login.Prepare() || login.origin.size() != 267 || login.library != "test library" ||
      login.labels.count("pluginLibrary")) return false;
  const auto fields = login.Form();
  if (!fields.public_first || fields.size() != 2 || fields.focus != 0 ||
      fields.secret(0) || !fields.secret(1)) return false;
  login.account = kUser;
  if (login.Form().focus != 1) return false;
  login.password.assign(AccountForm::kPasswordLimit, 'a');
  if (!login.Validate({}) || !login.password.empty()) return false;
  login.password.assign(AccountForm::kPasswordLimit - 1, 'a');
  if (login.Validate({}) || login.password.empty()) return false;
  login.ClearPasswords();
  auto& mail = login.email;
  mail.Select(AccountEmail::Page::registration);
  if (mail.can_submit() || !login.Validate({})) return false;
  mail.available = true;
  mail.Edit("person@example.test");
  if (!login.Validate({})) return false;
  mail.approval_required = true;
  if (login.Validate({})) return false;
  mail.Receive("pending-approval");
  mail.poll = {};
  if (mail.due(false) || !mail.due(true) || mail.can_submit()) return false;
  mail.Edit("other@example.test");
  if (mail.waiting() || mail.due(true)) return false;
  mail.Edit("person@example.test");
  if (!mail.waiting()) return false;
  mail.Select(AccountEmail::Page::recovery);
  if (mail.waiting()) return false;
  mail.expires = std::chrono::steady_clock::now() + std::chrono::seconds(75);
  const auto countdown = mail.Countdown("{time} · {time}");
  const auto separator = countdown.find(" · ");
  if (countdown.find("{time}") != std::string::npos || separator == std::string::npos ||
      countdown.substr(0, separator) != countdown.substr(separator + std::string(" · ").size())) return false;
  mail.expires = std::chrono::steady_clock::now();
  if (!mail.due(false) || !mail.Countdown("{time}").empty()) return false;
  login.password = "0123456789012345";
  login.replacement = "test-passphrase";
  if (!login.Validate("test-passphrase") || !login.password.empty() || !login.replacement.empty()) return false;
  mail.Receive("account_email_unknown");
  if (mail.verifying() || mail.notice != "recoveryUnknown" || !mail.recovery()) return false;

  AccountRequest change;
  change.method = "changePassword";
  change.attempt = 1;
  change.labels = login.labels;
  change.labels.emplace("currentPassword", "Current");
  change.labels.emplace("newPassword", "New");
  change.labels.emplace("passwordMismatch", "Mismatch");
  if (change.Prepare()) return false;
  change.labels["repeatPassword"] = "Repeat";
  if (!change.Prepare()) return false;
  const auto passwords = change.Form();
  if (passwords.public_first || passwords.size() != 3 || passwords.focus != 0) return false;
  for (int i = 0; i < passwords.size(); ++i) {
    if (!passwords.secret(i)) return false;
  }
  change.password = "old-Passphrase";
  change.replacement = "new-Passphrase";
  const char* error = change.Validate("different");
  return error && std::string_view(error) == "passwordMismatch" &&
         change.password.empty() && change.replacement.empty();
}

class Driver {
 public:
  AccountReply Call(std::unique_ptr<AccountRequest> request, bool cancel = false) {
    auto method = request->method;
    if (!worker_.Submit(std::move(request))) std::abort();
    Wait(method);
    if (cancel) {
      worker_.Cancel();
      Wait("cancel");
    }
    auto reply = worker_.Take();
    if (cancel ? !reply.cancelled : !reply.completed) std::abort();
    return reply;
  }

  void Wait(const std::string& method) {
    std::unique_lock lock(mutex_);
    if (!ready_.wait_for(lock, std::chrono::seconds(5), [this] { return notified_; })) {
      std::cerr << method << " timed out\n";
      std::abort();
    }
    notified_ = false;
  }

  AccountReply Command(std::string method, std::string argument = {},
                       std::vector<uint8_t> pixels = {}) {
    auto request = std::make_unique<AccountRequest>();
    request->method = std::move(method);
    request->attempt = 1;
    request->argument = std::move(argument);
    request->pixels = std::move(pixels);
    if (request->method == "changePassword") {
      request->password.assign(64, 'a');
      request->replacement = "new-Passphrase";
    }
    return Call(std::move(request));
  }

 private:
  std::mutex mutex_;
  std::condition_variable ready_;
  bool notified_ = false;
  AccountWorker worker_{[this] {
    std::lock_guard lock(mutex_);
    notified_ = true;
    ready_.notify_one();
  }};
};

struct Selection {
  std::string digest, origin, profile;

  explicit Selection(const char* binding) : digest(binding) {
    std::getline(std::cin, origin);
    std::getline(std::cin, profile);
  }

  std::unique_ptr<AccountRequest> Login(int attempt, int previous) const {
    auto request = std::make_unique<AccountRequest>();
    request->method = previous ? "signIn" : "resume";
    request->attempt = attempt;
    request->switch_from = previous;
    request->digest = digest;
    request->origin = origin;
    request->profile = profile;
    request->account = kUser;
    if (previous) request->restore_user = kUser;
    return request;
  }
};

int Email(const Selection& selected) {
  Driver driver;
  auto form = selected.Login(1, 0);
  form->method = "signIn";
  auto& email = form->email;
  email.enabled = email.available = email.configured = email.approval_required = true;
  email.Select(AccountEmail::Page::registration);
  email.Edit("Fixture@EXAMPLE.test");
  auto submit = [&](std::string_view expected) {
    form = driver.Call(std::move(form)).form;
    return form && form->email.notice == expected && form->password.empty() && form->replacement.empty();
  };
  if (form->Validate({}) || !submit("pending-approval") || !email.waiting()) return 41;
  if (!submit("approved") || email.waiting()) return 42;
  if (!submit("registrationSent") || !email.verifying()) return 43;
  const auto expires = email.expires;
  for (auto code : {"00000000", "12345678"}) {
    form->password = code;
    form->replacement = "test-passphrase";
    if (form->Validate("test-passphrase")) return 44;
    if (code[0] == '0') {
      if (!submit("verificationRetry") || expires != email.expires) return 45;
    } else if (!submit("created") || email.active() || form->account != "Fixture@example.test") {
      return 46;
    }
  }
  email.Select(AccountEmail::Page::recovery);
  if (!submit("recoveryDelivery") || !email.verifying()) return 47;
  form->password = "abcdefgh23456789";
  form->replacement = "test-passphrase";
  if (form->Validate("test-passphrase") || !submit("recovered") || email.active()) return 48;
  return 0;
}

int Administrator(const Selection& selected) {
  Driver driver;
  auto login = selected.Login(1, 0);
  login->administrator = true;
  auto reply = driver.Call(std::move(login));
  if (!reply.error.empty() || reply.json.find("administrator") == std::string::npos) return 30;
  auto request = [&](std::string method, std::string argument, std::string digest) {
    auto action = std::make_unique<AccountRequest>();
    action->method = std::move(method);
    action->attempt = 1;
    action->digest = std::move(digest);
    action->argument = std::move(argument);
    return driver.Call(std::move(action));
  };
  if (request("manageAdministrator", R"("stop")", "wrong").error.empty()) return 31;
  reply = request("manageAdministrator", R"("stop")", selected.digest);
  if (!reply.error.empty() || reply.json.find("stopped") == std::string::npos) return 32;
  reply = request("signOut", {}, selected.digest);
  if (!reply.error.empty() || reply.ended != 1 || !removed) return 33;
  return 0;
}

int Switch(const Selection& first, const Selection& second) {
  Driver driver;
  if (driver.Call(first.Login(1, 0)).json.empty()) return 20;
  auto enter = driver.Call(second.Login(2, 1));
  if (!enter.form || !enter.form->restore_user.empty()) return 21;
  enter.form->password.assign(64, 'a');
  if (driver.Call(std::move(enter.form)).json.empty()) return 22;
  if (driver.Call(first.Login(3, 2)).json.empty()) return 23;
  auto forget = std::make_unique<AccountRequest>();
  forget->method = "forgetRecentLogin";
  forget->digest = second.digest;
  forget->account = kUser;
  if (!driver.Call(std::move(forget)).error.empty()) return 24;
  auto again = driver.Call(second.Login(4, 3));
  if (!again.form || again.form->account != kUser) return 25;
  again.form->password.assign(64, 'a');
  driver.Call(std::move(again.form), true);
  return writes == std::vector<std::string>{second.digest, first.digest} ? 0 : 26;
}
}  // namespace

namespace ekdys {
bool RegistrationKey::LoadOrCreate() {
  bytes.fill(9);
  return true;
}
SavedAccount::Status SavedAccount::Read(std::string_view digest, SavedAccount& record) {
  return record.Assign(digest, kUser, "0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a")
      ? Status::ready : Status::unavailable;
}
bool SavedAccount::Write(const SavedAccount& record) {
  writes.emplace_back(record.digest());
  return true;
}
bool SavedAccount::Remove() { return removed = true; }
}  // namespace ekdys

int main(int argc, char** argv) {
  if ((argc != 2 && argc != 3) || !AccountInputProtected()) return 1;
  if (!CheckForms()) return 16;
  const Selection first(argv[1]);
  if (argc == 3 && std::string_view(argv[2]) == "email") return Email(first);
  if (argc == 3 && std::string_view(argv[2]) == "admin") return Administrator(first);
  if (argc == 3) return Switch(first, Selection(argv[2]));
  Driver driver;
  auto result = driver.Call(first.Login(1, 0));
  if (result.json.find(kUser) == std::string::npos) {
    std::cerr << "resume failed: " << result.error << "\n";
    return 2;
  }

  auto replacement = std::make_unique<AccountRequest>();
  replacement->method = "signIn";
  replacement->attempt = 2;
  replacement->switch_from = 1;
  replacement->digest = argv[1];
  replacement->profile = "{}";
  if (driver.Call(std::move(replacement)).error.empty()) return 3;
  if (driver.Command("checkSession").json.empty()) return 4;
  if (driver.Command("workspace", R"({"operation":"presence","platform":null})").json.empty()) return 5;
  if (driver.Command("workspace", R"({"operation":"open"})").error != "account_workspace_unavailable") return 6;
  if (driver.Command("workspace", R"({"operation":"connection","request":{"action":"status"}})").json.empty()) return 7;
  auto profile = driver.Command("profile");
  if (profile.json.find("Member") == std::string::npos || profile.pixels.empty()) return 8;
  if (driver.Command("setNickname", "New").json.empty()) return 9;
  if (driver.Command("setAvatar", {}, std::move(profile.pixels)).json.empty()) return 10;
  if (driver.Command("withdrawAvatar", "08080808080808080808080808080808").json.empty()) return 11;
  if (driver.Command("announcement", R"({"ack":null,"showing":null})").json.empty()) return 12;
  if (driver.Command("changePassword").error != "account_password_rejected") return 13;
  auto logout = driver.Command("signOut");
  if (!logout.error.empty() || logout.ended != 1 || !removed) return 14;
  if (driver.Command("checkSession").error.empty()) return 15;
  return 0;
}
