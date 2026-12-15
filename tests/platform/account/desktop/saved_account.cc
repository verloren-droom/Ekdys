#include "apps/ekdys-client/desktop/saved_account.h"

#include <iostream>
#include <string>

#ifdef _WIN32
#include <windows.h>
#include <wincred.h>
#endif

namespace {

using ekdys::SavedAccount;
using Status = SavedAccount::Status;
const std::string kDigest(SavedAccount::kDigestBytes, 'a');
const std::string kOtherDigest(SavedAccount::kDigestBytes, 'b');
const std::string kUser = "user:" + std::string(32, 'c');
const std::string kToken(SavedAccount::kTokenBytes, 'd');

bool Check(std::string_view operation) {
  if (operation == "create-key" || operation == "read-key" || operation == "locked-key") {
    ekdys::RegistrationKey key;
    key.bytes.fill(operation == "create-key" ? 9 : 7);
    if (operation == "locked-key") return !key.LoadOrCreate();
    return key.LoadOrCreate() && std::all_of(key.bytes.begin(), key.bytes.end(),
                                            [](uint8_t byte) { return byte == 9; });
  }
#ifdef _WIN32
  if (operation == "remove-key") {
    return CredDeleteW(L"app.ekdys.registration.test/applicant" EKDYS_TEST_ACCOUNT_STORE_SUFFIX,
                       CRED_TYPE_GENERIC, 0) || GetLastError() == ERROR_NOT_FOUND;
  }
#endif
  SavedAccount account;
  SavedAccount result;
  if (account.Assign(kDigest, kUser, std::string(SavedAccount::kTokenBytes, '0'))) {
    return false;
  }
  if (!account.Assign(kDigest, kUser, kToken)) return false;
  if (operation == "write") {
    return SavedAccount::Read(kDigest, result) == Status::missing &&
           SavedAccount::Write(account);
  }
  if (operation == "replace") {
    return account.Assign(kOtherDigest, kUser, kToken) && SavedAccount::Write(account);
  }
  if (operation == "read" || operation == "read-replacement") {
    const auto& digest = operation == "read" ? kDigest : kOtherDigest;
    const auto& other = operation == "read" ? kOtherDigest : kDigest;
    return SavedAccount::Read(digest, result) == Status::ready &&
           result.digest() == digest && result.user() == kUser && result.token() == kToken &&
           SavedAccount::Read(other, result) == Status::missing && result.token().front() == 0;
  }
  if (operation == "remove") {
    return SavedAccount::Remove() && SavedAccount::Remove() &&
           SavedAccount::Read(kDigest, result) == Status::missing &&
           SavedAccount::Read(kOtherDigest, result) == Status::missing;
  }
  if (operation == "unavailable") {
    return SavedAccount::Read(kDigest, account) == Status::unavailable &&
           account.token().front() == 0 && account.Assign(kDigest, kUser, kToken) &&
           !SavedAccount::Write(account) && !SavedAccount::Remove();
  }
  return false;
}

}  // namespace

int main(int argc, char* argv[]) {
  if (argc != 2) return 2;
  if (Check(argv[1])) return 0;
  std::cerr << "Account storage check failed during " << argv[1] << '\n';
  return 1;
}
