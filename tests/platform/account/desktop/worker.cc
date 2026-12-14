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

class Driver {
 public:
  AccountReply Call(std::unique_ptr<AccountRequest> request) {
    auto method = request->method;
    if (!worker_.Submit(std::move(request))) std::abort();
    std::unique_lock lock(mutex_);
    if (!ready_.wait_for(lock, std::chrono::seconds(5), [this] { return notified_; })) {
      std::cerr << method << " timed out\n";
      std::abort();
    }
    notified_ = false;
    auto reply = worker_.Take();
    if (!reply.completed) std::abort();
    return reply;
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
}  // namespace

namespace ekdys {
SavedAccount::Status SavedAccount::Read(std::string_view digest, SavedAccount& record) {
  return record.Assign(digest, kUser, "0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a")
      ? Status::ready : Status::unavailable;
}
bool SavedAccount::Write(const SavedAccount&) { return false; }
bool SavedAccount::Remove() { return removed = true; }
}  // namespace ekdys

int main(int argc, char** argv) {
  if (argc != 2 || !AccountInputProtected()) return 1;
  auto login = std::make_unique<AccountRequest>();
  login->method = "resume";
  login->attempt = 1;
  login->digest = argv[1];
  std::getline(std::cin, login->origin);
  login->profile.assign(std::istreambuf_iterator<char>(std::cin), {});
  Driver driver;
  auto result = driver.Call(std::move(login));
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
