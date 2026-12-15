#ifndef EKDYS_DESKTOP_SAVED_ACCOUNT_H_
#define EKDYS_DESKTOP_SAVED_ACCOUNT_H_

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <string_view>

namespace ekdys {

struct RegistrationKey {
  std::array<uint8_t, 32> bytes{};
  RegistrationKey() = default;
  RegistrationKey(const RegistrationKey&) = delete;
  RegistrationKey& operator=(const RegistrationKey&) = delete;
  ~RegistrationKey() {
    volatile uint8_t* data = bytes.data();
    for (size_t i = 0; i < bytes.size(); ++i) data[i] = 0;
  }

  // The caller supplies random material only for first use.
  bool LoadOrCreate();
};

class SavedAccount {
 public:
  enum class Status { ready, missing, unavailable };

  // Called on the account worker. Read never hands an invalid or mismatched
  // secret to the caller. A valid record belongs to this OS user and machine.
  static Status Read(std::string_view digest, SavedAccount& result);
  static bool Write(const SavedAccount& account);
  static bool Remove();

  SavedAccount() = default;
  SavedAccount(const SavedAccount&) = delete;
  SavedAccount& operator=(const SavedAccount&) = delete;
  ~SavedAccount() { Clear(); }

  static constexpr size_t kDigestBytes = 64;
  static constexpr size_t kUserBytes = 37;
  static constexpr size_t kTokenBytes = 64;
  static constexpr size_t kTokenOffset = kDigestBytes + kUserBytes;
  static constexpr size_t kBytes = kTokenOffset + kTokenBytes;

  std::string_view digest() const { return {data_.data(), kDigestBytes}; }
  std::string_view user() const { return {data_.data() + kDigestBytes, kUserBytes}; }
  std::string_view token() const { return {data_.data() + kTokenOffset, kTokenBytes}; }

  bool Assign(std::string_view digest, std::string_view user,
              std::string_view token) {
    if (!Hex(digest, kDigestBytes) || user.size() != kUserBytes ||
        user.substr(0, 5) != "user:" || !Hex(user.substr(5), 32) ||
        !Hex(token, kTokenBytes)) return false;
    std::copy(digest.begin(), digest.end(), data_.begin());
    std::copy(user.begin(), user.end(), data_.begin() + kDigestBytes);
    std::copy(token.begin(), token.end(), data_.begin() + kTokenOffset);
    return true;
  }

 private:
  static bool Hex(std::string_view value, size_t size) {
    return value.size() == size &&
           value.find_first_not_of("0123456789abcdef") == std::string_view::npos &&
           value.find_first_not_of('0') != std::string_view::npos;
  }

  void Clear() {
    // Volatile stores retain the erasure even when the record is being destroyed.
    volatile char* bytes = data_.data();
    for (size_t index = 0; index < data_.size(); ++index) bytes[index] = 0;
  }

  bool Decode(std::string_view payload) {
    return payload.size() == kBytes &&
           Assign(payload.substr(0, kDigestBytes), payload.substr(kDigestBytes, kUserBytes),
                  payload.substr(kTokenOffset, kTokenBytes));
  }

  std::array<char, kBytes> data_{};
};

}  // namespace ekdys

#endif  // EKDYS_DESKTOP_SAVED_ACCOUNT_H_
