#include "../../desktop/saved_account.h"

#include <windows.h>
#include <wincred.h>

namespace ekdys {
namespace {

#ifdef EKDYS_TEST_ACCOUNT_STORE_SUFFIX
wchar_t kTarget[] = L"app.ekdys.account.test/remembered-session" EKDYS_TEST_ACCOUNT_STORE_SUFFIX;
#else
wchar_t kTarget[] = L"app.ekdys.account/remembered-session";
#endif
static_assert(SavedAccount::kBytes <= CRED_MAX_CREDENTIAL_BLOB_SIZE);

struct CredentialOwner {
  PCREDENTIALW value = nullptr;
  ~CredentialOwner() {
    if (!value) return;
    if (value->CredentialBlob && value->CredentialBlobSize) {
      SecureZeroMemory(value->CredentialBlob, value->CredentialBlobSize);
    }
    CredFree(value);
  }
};

}  // namespace

SavedAccount::Status SavedAccount::Read(std::string_view digest, SavedAccount& result) {
  result.Clear();
  CredentialOwner credential;
  if (!CredReadW(kTarget, CRED_TYPE_GENERIC, 0, &credential.value)) {
    return GetLastError() == ERROR_NOT_FOUND ? Status::missing : Status::unavailable;
  }
  const auto& record = *credential.value;
  if (record.Persist != CRED_PERSIST_LOCAL_MACHINE ||
      record.CredentialBlobSize != kBytes || !record.CredentialBlob) {
    return Status::unavailable;
  }
  const std::string_view bytes(reinterpret_cast<const char*>(record.CredentialBlob),
                               record.CredentialBlobSize);
  if (!result.Decode(bytes)) return Status::unavailable;
  if (result.digest() == digest) return Status::ready;
  result.Clear();
  return Status::missing;
}

bool SavedAccount::Write(const SavedAccount& account) {
  if (account.data_[0] == 0) return false;
  SavedAccount existing;
  if (Read(account.digest(), existing) == Status::unavailable) return false;
  CREDENTIALW record{};
  record.Type = CRED_TYPE_GENERIC;
  record.TargetName = kTarget;
  record.CredentialBlobSize = static_cast<DWORD>(account.data_.size());
  // CredWriteW borrows and copies the bytes without changing them.
  record.CredentialBlob = reinterpret_cast<LPBYTE>(const_cast<char*>(account.data_.data()));
  record.Persist = CRED_PERSIST_LOCAL_MACHINE;
  return CredWriteW(&record, 0) != FALSE;
}

bool SavedAccount::Remove() {
  return CredDeleteW(kTarget, CRED_TYPE_GENERIC, 0) || GetLastError() == ERROR_NOT_FOUND;
}

}  // namespace ekdys
