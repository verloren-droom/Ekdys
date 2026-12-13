#include "apps/ekdys-client/desktop/saved_account.h"

#include <iostream>
#include <string>

namespace {

using ekdys::SavedAccount;
using Status = SavedAccount::Status;
const std::string kDigest(SavedAccount::kDigestBytes, 'a');
const std::string kOtherDigest(SavedAccount::kDigestBytes, 'b');
const std::string kUser = "user:" + std::string(32, 'c');
const std::string kToken(SavedAccount::kTokenBytes, 'd');

bool Check(std::string_view operation) {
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
