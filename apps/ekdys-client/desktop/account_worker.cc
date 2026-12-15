#include "account_worker.h"

#include "account_ffi.h"
#include "saved_account.h"

#include <algorithm>
#include <utility>

namespace ekdys {
namespace {
constexpr char kFailed[] = "account_connection_failed";
constexpr char kStorageFailed[] = "account_storage_failed";
constexpr char kRotationUnknown[] = "account_password_change_unknown";
constexpr size_t kRecentLimit = 8;

void Erase(std::string& secret) {
  volatile char* data = secret.data();
  for (size_t i = 0; i < secret.size(); ++i) data[i] = 0;
  secret.clear();
}

bool Forget(std::string_view digest, std::string_view user) {
  SavedAccount saved;
  const auto status = SavedAccount::Read(digest, saved);
  if (status == SavedAccount::Status::unavailable) return false;
  return status == SavedAccount::Status::missing || saved.user() != user ||
         SavedAccount::Remove();
}

std::unique_ptr<AccountTransport> Open(AccountTransport::Operation operation, const std::string& digest) {
  std::string path;
  ekdys_account_cli(&path, [](void* destination, Bytes value) {
    static_cast<std::string*>(destination)->assign(value.text());
  });
  if (path.empty()) return {};
  return AccountTransport::Open(path, operation, digest);
}

struct Exchange {
  AccountTransport& transport;
  AccountReply& reply;
  SavedAccount* record = nullptr;
  std::string_view digest{};
  const AccountTransport::Deadline deadline =
      std::chrono::steady_clock::now() + std::chrono::seconds(15);

  AccountChannel Channel() {
    return {
        this,
        [](void* context, uint8_t* buffer, size_t size) {
          auto& io = *static_cast<Exchange*>(context);
          return io.transport.Read(buffer, size, io.deadline).count;
        },
        [](void* context, const uint8_t* buffer, size_t size) {
          auto& io = *static_cast<Exchange*>(context);
          return io.transport.Write(buffer, size, io.deadline).count;
        },
        [](void* context, Bytes json, Bytes pixels) {
          auto& result = static_cast<Exchange*>(context)->reply;
          result.json.assign(json.text());
          if (pixels.size) result.pixels.assign(pixels.data, pixels.data + pixels.size);
        },
        [](void* context, Bytes user, Bytes token) {
          auto& io = *static_cast<Exchange*>(context);
          if (!io.record || !io.record->Assign(io.digest, user.text(), token.text())) {
            io.reply.error = kFailed;
          }
        },
        [](void* context, Bytes code) {
          static_cast<Exchange*>(context)->reply.error.assign(code.text());
        },
    };
  }
};
}  // namespace

bool AccountRequest::Prepare() {
  auto take = [this](const char* key) {
    auto field = labels.extract(key);
    return field ? std::move(field.mapped()) : std::string{};
  };
  administrator = method == "signInAdministrator" || method == "resumeAdministrator";
  if (administrator) method = method == "signInAdministrator" ? "signIn" : "resume";
  if (method == "signIn" || method == "resume") {
    profile = take("publicProfile");
    digest = take("connectionSha256");
    origin = take("origin");
    library = take("pluginLibrary");
    account = take("initialAccount");
    if (method == "signIn" && switch_from > 0) restore_user = take("restoreUser");
    if (attempt <= 0 || origin.empty() || origin.size() > 267 ||
        profile.empty() || profile.size() > 131072 || !AccountBinding(digest)) return false;
  } else if (method == "forgetRecentLogin") {
    digest = take("digest");
    account = take("id");
    return AccountBinding(digest) && ekdys_account_valid(View(account), false);
  } else if (method == "forgetLogin") {
    return true;
  } else {
    argument = take("argument");
    digest = take("connectionSha256");
    if (attempt <= 0 || argument.size() > 16384) return false;
  }
  if (method == "signIn" || method == "changePassword") {
    for (auto key : {"title", "submit", "cancel", "showInput", "hideInput", "invalidPassword"}) {
      if (labels[key].empty()) return false;
    }
    const auto form = Form();
    for (int i = 0; i < form.size(); ++i) {
      if (labels[form.labels[i]].empty()) return false;
    }
    if (labels[form.public_first ? "invalidAccount" : "passwordMismatch"].empty()) return false;
    if (email_labels.empty()) return true;
    if (administrator || method != "signIn" || labels["register"].empty() ||
        labels["forgotPassword"].empty()) return false;
    for (auto key : {"mailbox", "registrationCode", "recoveryCode", "send", "sendApplication",
                     "approvalRetry", "codeExpires", "deliveryUnknown", "recoveryDelivery",
                     "verificationRetry", "registrationEnded", "recoveryEnded", "registrationFailed",
                     "recoveryFailed", "registrationUnknown", "recoveryUnknown", "registrationSent",
                     "created", "recovered", "pending-approval", "waitingApproval", "approved",
                     "rejected", "not-submitted", "email-unavailable", "mail-not-configured",
                     "email-route-unavailable", "mailbox-in-use", "invalid", "confirm", "newPassword",
                     "repeatPassword", "invalidPassword", "passwordMismatch"}) {
      if (email_labels[key].empty()) return false;
    }
    email.enabled = true;
    if (ekdys_email_valid(View(account), false, false)) email.Edit(account);
    return true;
  }
  return method == "manageAdministrator" || method == "resume" || method == "signOut" || method == "profile" ||
         method == "checkSession" || method == "setAvatar" || method == "setNickname" ||
         method == "withdrawAvatar" || method == "workspace" || method == "announcement";
}

AccountRequest::~AccountRequest() {
  ClearPasswords();
  if (method == "manageAdministrator") Erase(argument);
}

void AccountRequest::ClearPasswords() {
  Erase(password);
  Erase(replacement);
}

struct AccountWorker::Registration {
  std::unique_ptr<AccountTransport> transport;
  std::unique_ptr<FrontendRegistration, decltype(&ekdys_email_release)> flow{
      nullptr, ekdys_email_release};
};

struct AccountWorker::Session {
  int64_t attempt = 0;
  bool administrator = false;
  std::string profile, origin, library, digest, account;
  std::unique_ptr<SavedAccount> recovery;
  std::unique_ptr<AccountTransport> transport;
  std::unique_ptr<FrontendSession, decltype(&ekdys_account_release)> frontend{
      nullptr, ekdys_account_release};
};

AccountWorker::AccountWorker(std::function<void()> notify)
    : notify_(std::move(notify)), worker_(&AccountWorker::Run, this) {}

AccountWorker::~AccountWorker() {
  {
    std::lock_guard lock(mutex_);
    stop_ = true;
    Interrupt();
  }
  worker_.join();
}

void AccountWorker::Interrupt() {
  if (interruptible_) interruptible_->Cancel();
  ready_.notify_one();
}

bool AccountWorker::Submit(std::unique_ptr<AccountRequest> request) {
  std::lock_guard lock(mutex_);
  if (busy_ || cancel_ || reply_.completed) return false;
  busy_ = true;
  pending_ = std::move(request);
  if (interruptible_) interruptible_->Wake();
  ready_.notify_one();
  return true;
}

void AccountWorker::Cancel() {
  std::lock_guard lock(mutex_);
  cancel_ = true;
  Interrupt();
}

bool AccountWorker::Cancelled() {
  std::lock_guard lock(mutex_);
  return stop_ || cancel_;
}

AccountReply AccountWorker::Take() {
  std::lock_guard lock(mutex_);
  // A completion already posted to the UI must not overtake a later cancel.
  if (cancel_) return {};
  ready_.notify_one();
  return std::exchange(reply_, {});
}

void AccountWorker::Run() {
  std::unique_lock lock(mutex_);
  while (!stop_) {
    if (cancel_) {
      pending_.reset();
      lock.unlock();
      registration_.reset();
      active_.reset();
      lock.lock();
      cancel_ = busy_ = false;
      reply_ = {};
      reply_.cancelled = true;
    } else if (pending_) {
      auto request = std::move(pending_);
      lock.unlock();
      Process(std::move(request));
      lock.lock();
      continue;
    } else if (active_ && active_->transport) {
      interruptible_ = active_->transport.get();
      lock.unlock();
      const bool work = active_->transport->WaitForWork();
      lock.lock();
      interruptible_ = nullptr;
      if (work || cancel_ || stop_) continue;
      if (active_->administrator) {
        lock.unlock();
        active_->frontend.reset();
        active_->transport.reset();
        lock.lock();
        continue;
      }
      const auto ended = active_->attempt;
      lock.unlock();
      active_.reset();
      lock.lock();
      reply_.ended = ended;
    } else {
      ready_.wait(lock, [this] { return stop_ || cancel_ || pending_; });
      continue;
    }
    lock.unlock();
    notify_();
    lock.lock();
  }
  lock.unlock();
  registration_.reset();
  active_.reset();
}

void AccountWorker::Process(std::unique_ptr<AccountRequest> request) {
  AccountReply result;
  std::unique_ptr<Session> next;
  const bool sign_in = request->method == "signIn";
  if (request->method == "dismissEmail") {
    registration_.reset();
  } else if (sign_in && request->email.active()) {
    Register(*request);
    result.form = std::move(request);
  } else if (sign_in || request->method == "resume") {
    if (request->switch_from != (active_ ? active_->attempt : 0)) {
      result.error = kFailed;
    } else {
      next = Login(*request, result);
      if (!next && !request->restore_user.empty()) {
        // A missing or expired in-memory login returns the original prefilled form.
        request->restore_user.clear();
        result = {};
        result.form = std::move(request);
      }
    }
  } else {
    Execute(*request, result);
  }
  request.reset();
  std::unique_lock lock(mutex_);
  if (cancel_ || stop_) return;
  busy_ = false;
  result.completed = true;
  if (!result.ended) result.ended = reply_.ended;
  if (!result.storage_unavailable) result.storage_unavailable = reply_.storage_unavailable;
  reply_ = std::move(result);
  lock.unlock();
  notify_();
  if (!next) return;

  // Take and Cancel serialize on the same mutex. Only a delivered login may
  // replace the persistent selection. OS storage never runs under the UI lock.
  lock.lock();
  ready_.wait(lock, [this] { return !reply_.completed || cancel_ || stop_; });
  if (reply_.completed) return;
  lock.unlock();
  Activate(std::move(next));
  if (sign_in && !SavedAccount::Write(*active_->recovery)) {
    lock.lock();
    reply_.storage_unavailable = active_->attempt;
    lock.unlock();
    notify_();
  }
}

void AccountWorker::Register(AccountRequest& request) {
  using Clock = std::chrono::steady_clock;
  auto& email = request.email;
  auto flow = std::move(registration_);
  if (request.switch_from != (active_ ? active_->attempt : 0)) {
    request.ClearPasswords();
    return email.Receive({});
  }
  RegistrationKey key;
  if (email.verifying()) {
    if (!flow || Clock::now() >= email.expires) {
      request.ClearPasswords();
      return email.Receive("verification-ended");
    }
  } else {
    if (!ekdys_email_random(key.bytes.data()) || !key.LoadOrCreate()) return email.Receive({});
    flow = std::make_unique<Registration>();
    flow->transport = Open(AccountTransport::Operation::registration, request.digest);
    if (!flow->transport) return email.Receive({});
  }
  {
    std::lock_guard lock(mutex_);
    if (cancel_ || stop_) return;
    interruptible_ = flow->transport.get();
  }
  AccountReply result;
  const auto limit = Clock::now() + std::chrono::seconds(15);
  Exchange exchange{*flow->transport, result, nullptr, {}, email.verifying() ?
                    std::min(limit, email.expires) : limit};
  auto channel = exchange.Channel();
  uint32_t remaining = 0;
  if (email.verifying()) {
    ekdys_email_answer(&channel, flow->flow.get(), View(request.password), View(request.replacement));
    request.ClearPasswords();
  } else {
    flow->flow.reset(ekdys_email_start(&channel, View(request.profile), View(request.digest),
        View(email.mailbox), View(email.Action()), {key.bytes.data(), key.bytes.size()}, &remaining));
  }
  const bool challenge = remaining || result.json == "verificationRetry";
  if (!challenge && result.error.empty() && !flow->transport->Finish(exchange.deadline)) {
    if (result.json == "completed") result.error = "account_email_unknown";
    result.json.clear();
  }
  {
    std::lock_guard lock(mutex_);
    interruptible_ = nullptr;
    if (cancel_ || stop_) return;
  }
  if (challenge) {
    if (remaining) {
      email.expires = Clock::now() + std::chrono::milliseconds(remaining);
      if (!email.recovery()) {
        email.applicant = email.mailbox;
        email.status = "approved";
      }
    }
    email.notice = remaining && email.recovery() ? "recoveryDelivery" : result.json;
    registration_ = std::move(flow);
    return;
  }
  if (result.json == "completed") request.account = email.mailbox;
  if (result.error == "account_email_unknown") result.json = result.error;
  email.Receive(std::move(result.json));
}

std::unique_ptr<SavedAccount> AccountWorker::TakeRecent(
    std::string_view digest, std::string_view user) {
  auto match = std::find_if(recent_.begin(), recent_.end(), [&](const auto& saved) {
    return saved->digest() == digest && saved->user() == user;
  });
  if (match == recent_.end()) return {};
  auto record = std::move(*match);
  recent_.erase(match);
  return record;
}

void AccountWorker::Activate(std::unique_ptr<Session> next) {
  const auto& selected = *next->recovery;
  TakeRecent(selected.digest(), selected.user());
  if (active_ && (active_->recovery->digest() != selected.digest() ||
                  active_->recovery->user() != selected.user())) {
    recent_.push_back(std::move(active_->recovery));
    if (recent_.size() > kRecentLimit) recent_.erase(recent_.begin());
  }
  active_ = std::move(next);
}

std::unique_ptr<AccountWorker::Session> AccountWorker::Login(
    AccountRequest& request, AccountReply& reply) {
  auto next = std::make_unique<Session>();
  next->attempt = request.attempt;
  const bool resume = request.method == "resume" || !request.restore_user.empty();
  next->recovery = request.restore_user.empty() ? std::make_unique<SavedAccount>()
      : TakeRecent(request.digest, request.restore_user);
  if (!next->recovery) return {};
  auto& record = *next->recovery;
  if (request.method == "resume") {
    const auto status = SavedAccount::Read(request.digest, record);
    if (status == SavedAccount::Status::unavailable) reply.storage_unavailable = request.attempt;
    if (status != SavedAccount::Status::ready) return {};
  }
  next->profile = request.profile;
  next->digest = request.digest;
  next->origin = request.origin;
  next->library = request.library;
  next->account = resume ? std::string(record.user()) : request.account;
  next->administrator = request.administrator;
  if (!resume && !request.administrator && request.labels.count("managementProfile")) {
    const auto& alternate = request.labels.at("managementProfile");
    const auto route = ekdys_account_route(View(request.profile), View(alternate),
        View(request.labels["managementSelectors"]), View(request.account), View(request.origin),
        &next->origin, [](void* origin, Bytes value) {
          static_cast<std::string*>(origin)->assign(value.text());
        });
    if (route < 0) {
      reply.error = kFailed;
      return {};
    }
    if (route == 1) {
      next->administrator = true;
      next->profile = alternate;
      next->digest = request.labels["managementDigest"];
    }
  }
  if (next->administrator) {
    if (!Manage(*next, reply, request)) return {};
    next->account = record.user();
  } else if (!Connect(*next, reply, request.password)) {
    return {};
  }
  if (!next->administrator) {
    next->profile = {};
    next->library = {};
    next->account = {};
    next->origin = {};
  }
  return next;
}

bool AccountWorker::Connect(Session& session, AccountReply& reply, std::string_view password) {
  auto transport = Open(AccountTransport::Operation::login, session.digest);
  if (!transport) {
    reply.error = kFailed;
    return false;
  }
  Exchange exchange{*transport, reply, session.recovery.get(), session.digest};
  const auto channel = exchange.Channel();
  const Credentials fields{View(session.profile), View(session.digest), View(session.origin),
                           View(session.account), View(password), password.empty() ? View(session.recovery->token()) : Bytes{},
                           View(session.library)};
  {
    std::lock_guard lock(mutex_);
    if (cancel_ || stop_) return false;
    interruptible_ = transport.get();
  }
  session.frontend.reset(ekdys_account_login(&channel, &fields));
  {
    std::lock_guard lock(mutex_);
    interruptible_ = nullptr;
    if (cancel_ || stop_ || !session.frontend || !reply.error.empty()) return false;
  }
  session.transport = std::move(transport);
  return true;
}

bool AccountWorker::Manage(Session& session, AccountReply& reply, AccountRequest& request) {
  const bool login = request.method == "signIn" || request.method == "resume";
  const bool revoke = request.method == "signOut";
  auto transport = Open(AccountTransport::Operation::management, session.digest);
  if (!transport) {
    reply.error = kFailed;
    return false;
  }
  Exchange exchange{*transport, reply, session.recovery.get(), session.digest};
  const auto channel = exchange.Channel();
  const Credentials fields{View(session.profile), View(session.digest), View(session.origin),
                           View(session.account), View(request.password),
                           request.password.empty() ? View(session.recovery->token()) : Bytes{}, {}};
  {
    std::lock_guard lock(mutex_);
    if (cancel_ || stop_) return false;
    interruptible_ = transport.get();
  }
  const bool changed = ekdys_account_manage(&channel, &fields, View(request.argument), login, revoke);
  request.ClearPasswords();
  if (reply.error.empty() && !transport->Finish(exchange.deadline)) {
    reply.error = changed ? "account_management_unknown" : kFailed;
  }
  std::lock_guard lock(mutex_);
  interruptible_ = nullptr;
  return !cancel_ && !stop_ && reply.error.empty();
}

void AccountWorker::Execute(AccountRequest& request, AccountReply& reply) {
  const auto& method = request.method;
  if (method == "forgetLogin" || method == "forgetRecentLogin") {
    if (method == "forgetRecentLogin") TakeRecent(request.digest, request.account);
    const bool removed = method == "forgetLogin" ? SavedAccount::Remove()
                                                 : Forget(request.digest, request.account);
    if (!removed) reply.error = kStorageFailed;
    return;
  }
  if (!active_ || active_->attempt != request.attempt) {
    reply.error = kFailed;
    return;
  }
  if (active_->administrator) {
    if (method == "workspace") {
      if (!active_->transport) {
        AccountReply login;
        if (!Connect(*active_, login, {})) {
          reply.error = "account_workspace_unavailable";
          return;
        }
      }
    } else {
      if ((method != "manageAdministrator" && method != "signOut") || request.digest != active_->digest) {
        reply.error = kFailed;
        return;
      }
      Manage(*active_, reply, request);
      if (method == "signOut") {
        reply.ended = active_->attempt;
        if (!Forget(active_->digest, active_->account)) reply.error = kStorageFailed;
        active_.reset();
      }
      return;
    }
  } else if (method == "manageAdministrator" || (method == "signOut" && !request.digest.empty())) {
    reply.error = kFailed;
    return;
  }
  Exchange exchange{*active_->transport, reply};
  const auto channel = exchange.Channel();
  {
    std::lock_guard lock(mutex_);
    if (cancel_ || stop_) return;
    interruptible_ = active_->transport.get();
  }
  ekdys_account_command(&channel, active_->frontend.get(), View(method), View(request.argument),
                        {request.pixels.data(), request.pixels.size()}, View(request.password),
                        View(request.replacement));
  request.ClearPasswords();
  const bool rotation = method == "changePassword";
  const bool terminal = rotation || method == "signOut";
  if (terminal && reply.error.empty() && !active_->transport->Finish(exchange.deadline)) {
    reply.error = rotation ? kRotationUnknown : kFailed;
  }
  {
    std::lock_guard lock(mutex_);
    interruptible_ = nullptr;
  }
  if (reply.error == "account_password_rejected" ||
      reply.error == "account_workspace_unavailable") return;
  if (active_->administrator && !reply.error.empty()) {
    active_->frontend.reset();
    active_->transport.reset();
    return;
  }
  if (terminal || !reply.error.empty()) {
    reply.ended = active_->attempt;
    const auto& record = *active_->recovery;
    if (terminal && !Forget(record.digest(), record.user()) && reply.error.empty()) {
      reply.error = kStorageFailed;
    }
    active_.reset();
  }
}

}  // namespace ekdys
