#ifndef EKDYS_DESKTOP_ACCOUNT_TRANSPORT_H_
#define EKDYS_DESKTOP_ACCOUNT_TRANSPORT_H_

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>

namespace ekdys {

// A serial worker owns reads, writes and process reaping. A caller on another
// thread may only wake or cancel while the worker retains the object.
class AccountTransport {
 public:
  using Deadline = std::chrono::steady_clock::time_point;
  enum class Operation { login, management, registration };
  enum class Status { ready, disconnected, expired, cancelled, failed };

  struct Transfer {
    Status status;
    size_t count;
  };

  // The caller supplies the absolute, bundle-verified CLI location. Only the
  // operation and a public digest are passed to the child as arguments.
  static std::unique_ptr<AccountTransport> Open(const std::string& cli,
                                                 Operation operation,
                                                 const std::string& digest);
  ~AccountTransport();

  Transfer Read(uint8_t* bytes, size_t size, Deadline deadline);
  Transfer Write(const uint8_t* bytes, size_t size, Deadline deadline);

  // While idle the worker waits for a new command or an unexpected CLI exit.
  // Wake is sticky so a submission just before the wait cannot get lost.
  bool WaitForWork();
  void Wake();
  void Cancel();
  // Terminal operation. Keeps the channel open while the child finishes.
  bool Finish(Deadline deadline);

 private:
  class State;
  explicit AccountTransport(std::unique_ptr<State> state);
  std::unique_ptr<State> state_;
};

inline const char* AccountCommand(AccountTransport::Operation operation) {
  switch (operation) {
    case AccountTransport::Operation::login:
      return "connect-public-account";
    case AccountTransport::Operation::management:
      return "manage-public";
    case AccountTransport::Operation::registration:
      return "register-public";
  }
  return nullptr;
}

inline bool AccountBinding(const std::string& digest) {
  return digest.size() == 64 &&
         digest.find_first_not_of("0123456789abcdef") == std::string::npos &&
         digest.find_first_not_of('0') != std::string::npos;
}

}  // namespace ekdys

#endif  // EKDYS_DESKTOP_ACCOUNT_TRANSPORT_H_
