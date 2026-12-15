#ifndef EKDYS_DESKTOP_ACCOUNT_FFI_H_
#define EKDYS_DESKTOP_ACCOUNT_FFI_H_

#include <cstddef>
#include <cstdint>
#include <string_view>

namespace ekdys {

// Borrowed spans. Only the opaque session can outlive an FFI call.
struct Bytes {
  const uint8_t* data;
  size_t size;

  std::string_view text() const {
    return {reinterpret_cast<const char*>(data), size};
  }
};

inline Bytes View(std::string_view text) {
  return {reinterpret_cast<const uint8_t*>(text.data()), text.size()};
}

struct AccountChannel {
  void* context;
  size_t (*read)(void*, uint8_t*, size_t);
  size_t (*write)(void*, const uint8_t*, size_t);
  void (*deliver)(void*, Bytes, Bytes);
  void (*remember)(void*, Bytes, Bytes);
  void (*fail)(void*, Bytes);
};

struct Credentials {
  Bytes profile, binding, origin, account, password, resume, library;
};

struct FrontendSession;
struct FrontendRegistration;
extern "C" {
bool ekdys_account_protect();
void ekdys_account_cli(void* context, void (*deliver)(void*, Bytes));
bool ekdys_account_valid(Bytes value, bool secret);
bool ekdys_email_valid(Bytes value, bool code, bool recovery);
bool ekdys_email_random(uint8_t* output);
FrontendRegistration* ekdys_email_start(const AccountChannel* channel, Bytes profile, Bytes digest,
                                        Bytes mailbox, Bytes action, Bytes root, uint32_t* remaining_ms);
void ekdys_email_answer(const AccountChannel* channel, FrontendRegistration* flow, Bytes code, Bytes password);
void ekdys_email_release(FrontendRegistration* flow);
int32_t ekdys_account_route(Bytes account, Bytes management, Bytes selectors, Bytes user,
                            Bytes origin, void* context, void (*selected)(void*, Bytes));
bool ekdys_account_manage(const AccountChannel* channel, const Credentials* fields,
                          Bytes argument, bool signing_in, bool revoke);
FrontendSession* ekdys_account_login(const AccountChannel* channel, const Credentials* fields);
void ekdys_account_command(const AccountChannel* channel, FrontendSession* session,
                           Bytes method, Bytes argument, Bytes pixels, Bytes current,
                           Bytes replacement);
void ekdys_account_release(FrontendSession* session);
}

inline bool AccountInputProtected() {
  static const bool protected_input = ekdys_account_protect();
  return protected_input;
}

}  // namespace ekdys
#endif  // EKDYS_DESKTOP_ACCOUNT_FFI_H_
