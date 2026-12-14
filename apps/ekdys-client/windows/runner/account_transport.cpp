#include "../../desktop/account_transport.h"

#include "cli_process.h"

#include <algorithm>
#include <cstring>
#include <utility>

namespace ekdys {
namespace {

using Status = AccountTransport::Status;
using Deadline = AccountTransport::Deadline;
using Transfer = AccountTransport::Transfer;

DWORD Remaining(Deadline deadline) {
  const auto remaining = std::chrono::ceil<std::chrono::milliseconds>(
      deadline - std::chrono::steady_clock::now()).count();
  return static_cast<DWORD>(std::clamp<int64_t>(remaining, 0, INFINITE - 1));
}

Status PipeError(DWORD error) {
  switch (error) {
    case ERROR_BROKEN_PIPE:
    case ERROR_HANDLE_EOF:
    case ERROR_PIPE_NOT_CONNECTED:
    case ERROR_NO_DATA:
      return Status::disconnected;
    default:
      return Status::failed;
  }
}

}  // namespace

class AccountTransport::State {
 public:
  Transfer Run(uint8_t* read, const uint8_t* write, size_t size, Deadline deadline) {
    if (WaitForSingleObject(cancelled.get(), 0) == WAIT_OBJECT_0) return {Status::cancelled, 0};
    if (!Remaining(deadline)) return {Status::expired, 0};
    const HANDLE pipe = read ? process.output() : process.input();
    ResetEvent(io.get());
    OVERLAPPED operation{};
    operation.hEvent = io.get();
    const auto limit = static_cast<DWORD>(std::min<size_t>(size, MAXDWORD));
    DWORD count = 0;
    const BOOL done = read ? ReadFile(pipe, read, limit, &count, &operation)
                           : WriteFile(pipe, write, limit, &count, &operation);
    if (!done) {
      const DWORD error = GetLastError();
      if (error != ERROR_IO_PENDING) return {PipeError(error), 0};

      const HANDLE events[] = {cancelled.get(), io.get()};
      const DWORD result = WaitForMultipleObjects(2, events, FALSE, Remaining(deadline));
      if (result != WAIT_OBJECT_0 + 1) {
        CancelIoEx(pipe, &operation);
        // Windows can still access the buffer until the operation completes.
        GetOverlappedResult(pipe, &operation, &count, TRUE);
        if (result == WAIT_OBJECT_0) return {Status::cancelled, 0};
        if (result == WAIT_TIMEOUT) return {Status::expired, 0};
        return {Status::failed, 0};
      }
      if (!GetOverlappedResult(pipe, &operation, &count, FALSE)) {
        return {PipeError(GetLastError()), 0};
      }
    }
    return count ? Transfer{Status::ready, count} : Transfer{Status::disconnected, 0};
  }

  CliProcess process;
  CliProcess::Handle wake{CreateEventW(nullptr, FALSE, FALSE, nullptr)};
  CliProcess::Handle cancelled{CreateEventW(nullptr, TRUE, FALSE, nullptr)};
  CliProcess::Handle io{CreateEventW(nullptr, TRUE, FALSE, nullptr)};
};

AccountTransport::AccountTransport(std::unique_ptr<State> state)
    : state_(std::move(state)) {}
AccountTransport::~AccountTransport() = default;

std::unique_ptr<AccountTransport> AccountTransport::Open(
    const std::string& cli, Operation operation, const std::string& digest) {
  const auto* command = AccountCommand(operation);
  if (!command || !AccountBinding(digest) || cli.empty()
      || cli.find('\0') != std::string::npos || cli.size() >= 32767) return nullptr;
  const int size = static_cast<int>(cli.size());
  const int wide_size = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, cli.data(),
                                             size, nullptr, 0);
  if (wide_size <= 0) return nullptr;
  std::wstring wide(wide_size, L'\0');
  if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, cli.data(), size,
                          wide.data(), wide_size) != wide_size) return nullptr;
  const std::filesystem::path path(wide);
  if (!path.is_absolute()) return nullptr;
  std::error_code error;
  if (!RegularFile(path) || !std::filesystem::equivalent(path, BundledCli(), error)) {
    return nullptr;
  }
  auto state = std::make_unique<State>();
  std::wstring arguments = L"server ";
  arguments.append(command, command + std::strlen(command));
  arguments += L" ";
  arguments.append(digest.begin(), digest.end());
  if (!state->wake || !state->cancelled || !state->io || state->process.Launch(path, arguments)) return nullptr;
  return std::unique_ptr<AccountTransport>(new AccountTransport(std::move(state)));
}

Transfer AccountTransport::Read(uint8_t* bytes, size_t size, Deadline deadline) {
  return size ? state_->Run(bytes, nullptr, size, deadline) : Transfer{Status::ready, 0};
}

Transfer AccountTransport::Write(const uint8_t* bytes, size_t size, Deadline deadline) {
  return size ? state_->Run(nullptr, bytes, size, deadline) : Transfer{Status::ready, 0};
}

bool AccountTransport::WaitForWork() {
  const HANDLE events[] = {state_->process.exit_signal(), state_->wake.get()};
  return WaitForMultipleObjects(2, events, FALSE, INFINITE) == WAIT_OBJECT_0 + 1;
}

void AccountTransport::Wake() {
  SetEvent(state_->wake.get());
}

void AccountTransport::Cancel() {
  Wake();
  SetEvent(state_->cancelled.get());
}

bool AccountTransport::Finish(Deadline deadline) {
  auto& process = state_->process;
  const HANDLE events[] = {state_->cancelled.get(), process.exit_signal()};
  const DWORD result = WaitForMultipleObjects(2, events, FALSE, Remaining(deadline));
  if (result != WAIT_OBJECT_0 + 1) {
    process.CloseJob();
    WaitForSingleObject(process.exit_signal(), INFINITE);
    return false;
  }
  DWORD code = 0;
  return process.CollectExit(code) && code == 0;
}

}  // namespace ekdys
