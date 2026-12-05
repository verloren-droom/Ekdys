#include "launch_at_login.h"

#include <windows.h>

#include <array>
#include <cstring>
#include <memory>
#include <string>

namespace {

constexpr wchar_t kRunKey[] = L"Software\\Microsoft\\Windows\\CurrentVersion\\Run";
constexpr wchar_t kValueName[] = L"app.ekdys.client";
constexpr size_t kCommandCapacity = 260;

enum class Status { kDisabled, kEnabled, kConflict, kUnavailable };

std::wstring OwnCommand() {
  std::array<wchar_t, kCommandCapacity - 2> path{};
  const DWORD length = GetModuleFileNameW(nullptr, path.data(),
                                         static_cast<DWORD>(path.size()));
  if (length == 0 || length >= path.size()) return {};
  return L"\"" + std::wstring(path.data(), length) + L"\"";
}

Status ReadRegistration(const std::wstring& command) {
  if (command.empty()) return Status::kUnavailable;
  std::array<wchar_t, kCommandCapacity> data{};
  DWORD bytes = static_cast<DWORD>(sizeof(data));
  const LSTATUS result =
      RegGetValueW(HKEY_CURRENT_USER, kRunKey, kValueName,
                   RRF_RT_REG_SZ | RRF_NOEXPAND, nullptr, data.data(), &bytes);
  switch (result) {
    case ERROR_FILE_NOT_FOUND:
      return Status::kDisabled;
    case ERROR_MORE_DATA:
    case ERROR_UNSUPPORTED_TYPE:
      return Status::kConflict;
    case ERROR_SUCCESS:
      return bytes == (command.size() + 1) * sizeof(wchar_t) &&
                     std::memcmp(data.data(), command.c_str(), bytes) == 0
                 ? Status::kEnabled
                 : Status::kConflict;
    default:
      return Status::kUnavailable;
  }
}

const char* StatusName(Status status) {
  switch (status) {
    case Status::kDisabled: return "disabled";
    case Status::kEnabled: return "enabled";
    case Status::kConflict: return "conflict";
    case Status::kUnavailable: return "unavailable";
  }
  return "unavailable";
}

const char* UpdateRegistration(const std::wstring& command, bool enabled) {
  const Status current = ReadRegistration(command);
  if (current == Status::kConflict) return StatusName(current);
  if (current == Status::kUnavailable) return nullptr;
  if ((current == Status::kEnabled) == enabled) return StatusName(current);

  const LSTATUS result = enabled
      ? RegSetKeyValueW(HKEY_CURRENT_USER, kRunKey, kValueName, REG_SZ,
                       command.c_str(),
                       static_cast<DWORD>((command.size() + 1) * sizeof(wchar_t)))
      : RegDeleteKeyValueW(HKEY_CURRENT_USER, kRunKey, kValueName);
  if (result != ERROR_SUCCESS &&
      (enabled || result != ERROR_FILE_NOT_FOUND)) return nullptr;
  return StatusName(ReadRegistration(command));
}

}  // namespace

const char* GetLaunchAtLogin() {
  return StatusName(ReadRegistration(OwnCommand()));
}

const char* SetLaunchAtLogin(bool enabled) {
  const std::wstring command = OwnCommand();
  // Serialize changes from multiple Ekdys windows in the same login session.
  const std::unique_ptr<void, decltype(&CloseHandle)> mutex(
      CreateMutexW(nullptr, FALSE, L"Local\\app.ekdys.client.launch-at-login"),
      &CloseHandle);
  if (!mutex) return nullptr;
  const DWORD acquired = WaitForSingleObject(mutex.get(), 0);
  if (acquired != WAIT_OBJECT_0 && acquired != WAIT_ABANDONED) return nullptr;
  const char* status = UpdateRegistration(command, enabled);
  ReleaseMutex(mutex.get());
  return status;
}
