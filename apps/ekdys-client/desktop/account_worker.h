#ifndef EKDYS_DESKTOP_ACCOUNT_WORKER_H_
#define EKDYS_DESKTOP_ACCOUNT_WORKER_H_

#include <array>
#include <condition_variable>
#include <cstdint>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "account_transport.h"

namespace ekdys {

class SavedAccount;

struct AccountEmail {
  enum class Page { login, registration, recovery };
  static constexpr const char* tabs[] = {"submit", "register", "forgotPassword"};
  Page page = Page::login;
  bool enabled = false, available = false, configured = false, approval_required = false;
  std::string mailbox, applicant, status, notice;
  AccountTransport::Deadline expires{}, poll{};
  int poll_seconds = 8;

  bool active() const { return page != Page::login; }
  bool recovery() const { return page == Page::recovery; }
  bool verifying() const { return expires != AccountTransport::Deadline{}; }
  bool waiting() const;
  bool can_submit() const { return !active() || (available && !waiting()); }
  bool due(bool visible) const {
    const auto now = std::chrono::steady_clock::now();
    return (verifying() && now >= expires) || (visible && waiting() && now >= poll);
  }
  const char* Action() const;
  const char* Primary() const;
  void Edit(std::string value);
  void Select(Page selected);
  void Receive(std::string state);
  std::string Countdown(std::string text) const;
};

struct AccountForm {
  // Allow one excess character so an overlong paste fails validation.
  static constexpr int kNameLimit = 255;
  static constexpr int kPasswordLimit = 65;

  bool public_first;
  std::array<const char*, 3> labels;
  int focus;

  int size() const { return labels[2] ? 3 : labels[1] ? 2 : 1; }
  bool secret(int index) const { return !public_first || index != 0; }
};

struct AccountRequest {
  AccountRequest() = default;
  AccountRequest(const AccountRequest&) = delete;
  AccountRequest& operator=(const AccountRequest&) = delete;
  ~AccountRequest();

  std::string method, argument, profile, digest, origin, library, account, restore_user;
  std::string password, replacement;
  bool administrator = false;
  AccountEmail email;
  std::map<std::string, std::string> email_labels;
  std::vector<uint8_t> pixels;
  int64_t attempt = 0;
  int64_t switch_from = 0;
  std::map<std::string, std::string> labels;

  bool Prepare();
  AccountForm Form() const;
  const std::string& Text(const std::string& key) const;
  void ClearPasswords();
  const char* Validate(std::string_view repeated);
};

struct AccountReply {
  std::unique_ptr<AccountRequest> form;
  std::string json, error;
  std::vector<uint8_t> pixels;
  int64_t storage_unavailable = 0;
  int64_t ended = 0;
  bool completed = false;
  bool cancelled = false;
};

// A single worker owns every child and Rust session. The UI may interrupt
// transport I/O, but only the worker destroys it and acknowledges cancellation.
class AccountWorker {
 public:
  explicit AccountWorker(std::function<void()> notify);
  ~AccountWorker();
  bool Submit(std::unique_ptr<AccountRequest> request);
  void Cancel();
  AccountReply Take();

 private:
  struct Session;
  struct Registration;
  void Run();
  void Process(std::unique_ptr<AccountRequest> request);
  void Execute(AccountRequest& request, AccountReply& reply);
  void Register(AccountRequest& request);
  std::unique_ptr<Session> Login(AccountRequest& request, AccountReply& reply);
  std::unique_ptr<SavedAccount> TakeRecent(std::string_view digest, std::string_view user);
  bool Connect(Session& session, AccountReply& reply, std::string_view password);
  bool Manage(Session& session, AccountReply& reply, AccountRequest& request);
  void Activate(std::unique_ptr<Session> next);
  bool Cancelled();
  void Interrupt();

  std::function<void()> notify_;
  std::mutex mutex_;
  std::condition_variable ready_;
  bool stop_ = false, cancel_ = false, busy_ = false;
  std::unique_ptr<AccountRequest> pending_;
  AccountReply reply_;
  AccountTransport* interruptible_ = nullptr;
  std::unique_ptr<Session> active_;
  std::unique_ptr<Registration> registration_;
  std::vector<std::unique_ptr<SavedAccount>> recent_;
  std::thread worker_;
};

}  // namespace ekdys
#endif  // EKDYS_DESKTOP_ACCOUNT_WORKER_H_
