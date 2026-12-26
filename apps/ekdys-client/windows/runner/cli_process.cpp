#include "cli_process.h"

#include <objbase.h>
#include <sddl.h>

#include <array>
#include <cstdlib>
#include <utility>
#include <vector>

namespace {

using WindowsHandle = CliProcess::Handle;
constexpr DWORD kPipeBytes = 64 * 1024;
constexpr size_t kPathChars = 32767;

WindowsHandle Own(HANDLE handle) {
  return WindowsHandle(handle == INVALID_HANDLE_VALUE ? nullptr : handle);
}

using Descriptor = std::unique_ptr<void, decltype(&LocalFree)>;

Descriptor PrivateDescriptor() {
  HANDLE raw_token = nullptr;
  if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw_token)) {
    return {nullptr, LocalFree};
  }
  const WindowsHandle token(raw_token);
  DWORD bytes = 0;
  GetTokenInformation(token.get(), TokenUser, nullptr, 0, &bytes);
  if (!bytes) return {nullptr, LocalFree};
  std::vector<ULONG_PTR> buffer((bytes + sizeof(ULONG_PTR) - 1) / sizeof(ULONG_PTR));
  if (!GetTokenInformation(token.get(), TokenUser, buffer.data(), bytes, &bytes)) {
    return {nullptr, LocalFree};
  }
  PWSTR raw_sid = nullptr;
  const auto* user = reinterpret_cast<const TOKEN_USER*>(buffer.data());
  if (!ConvertSidToStringSidW(user->User.Sid, &raw_sid)) return {nullptr, LocalFree};
  const std::unique_ptr<wchar_t, decltype(&LocalFree)> sid(raw_sid, LocalFree);
  // Elevated tokens may default to the Administrators group as owner.
  const auto rules = std::wstring(L"O:") + sid.get() + L"D:P(A;;GA;;;" +
                     sid.get() + L")";
  PSECURITY_DESCRIPTOR descriptor = nullptr;
  if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          rules.c_str(), SDDL_REVISION_1, &descriptor, nullptr)) {
    return {nullptr, LocalFree};
  }
  return {descriptor, LocalFree};
}

struct Pipe {
  WindowsHandle server;
  WindowsHandle client;

  static Pipe Create(bool child_reads, SECURITY_ATTRIBUTES& security) {
    GUID id;
    std::array<wchar_t, 39> guid{};
    if (FAILED(CoCreateGuid(&id)) || !StringFromGUID2(id, guid.data(), 39)) return {};
    const auto name = std::wstring(L"\\\\.\\pipe\\app.ekdys.runtime.") + guid.data();
    const DWORD direction = child_reads ? PIPE_ACCESS_OUTBOUND : PIPE_ACCESS_INBOUND;
    auto server = Own(CreateNamedPipeW(
        name.c_str(), direction | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
        1, child_reads ? kPipeBytes : 0, child_reads ? 0 : kPipeBytes, 0, &security));
    if (!server) return {};
    // The server end remains private to the runner. Only its connected client
    // end may be inherited. Opening it connects the sole pipe instance.
    SECURITY_ATTRIBUTES inherited{sizeof(inherited), nullptr, TRUE};
    auto client = Own(CreateFileW(name.c_str(),
                                  (child_reads ? GENERIC_READ : GENERIC_WRITE) |
                                      FILE_READ_ATTRIBUTES | READ_CONTROL,
                                  0, &inherited, OPEN_EXISTING,
                                  FILE_FLAG_OVERLAPPED, nullptr));
    if (!client) return {};
    // Confirm the server sees the connection before transferring its client
    // handle. CreateFile has already attached it, so no wait is needed.
    OVERLAPPED connection{};
    WindowsHandle connected(CreateEventW(nullptr, TRUE, FALSE, nullptr));
    if (!connected) return {};
    connection.hEvent = connected.get();
    if (!ConnectNamedPipe(server.get(), &connection)) {
      const DWORD error = GetLastError();
      if (error != ERROR_PIPE_CONNECTED) {
        if (error == ERROR_IO_PENDING) {
          CancelIoEx(server.get(), &connection);
          DWORD count = 0;
          GetOverlappedResult(server.get(), &connection, &count, TRUE);
        }
        SetLastError(error);
        return {};
      }
    }
    return {std::move(server), std::move(client)};
  }
};

class Attributes {
 public:
  ~Attributes() { if (list_) DeleteProcThreadAttributeList(list_); }
  bool Initialize() {
    SIZE_T bytes = 0;
    InitializeProcThreadAttributeList(nullptr, 2, 0, &bytes);
    if (!bytes) return false;
    storage_.resize((bytes + sizeof(ULONG_PTR) - 1) / sizeof(ULONG_PTR));
    auto list = reinterpret_cast<LPPROC_THREAD_ATTRIBUTE_LIST>(storage_.data());
    if (!InitializeProcThreadAttributeList(list, 2, 0, &bytes)) return false;
    list_ = list;
    return true;
  }
  bool Set(DWORD_PTR attribute, void* value, SIZE_T bytes) const {
    return UpdateProcThreadAttribute(list_, 0, attribute, value, bytes, nullptr,
                                     nullptr) != FALSE;
  }
  LPPROC_THREAD_ATTRIBUTE_LIST get() const { return list_; }

 private:
  std::vector<ULONG_PTR> storage_;
  LPPROC_THREAD_ATTRIBUTE_LIST list_ = nullptr;
};

}  // namespace

bool RegularFile(const std::filesystem::path& path) {
  const DWORD attributes = GetFileAttributesW(path.c_str());
  return attributes != INVALID_FILE_ATTRIBUTES &&
         !(attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT));
}

std::filesystem::path BundledCli() {
  std::wstring image(MAX_PATH, L'\0');
  DWORD length = GetModuleFileNameW(nullptr, image.data(), MAX_PATH);
  if (length == MAX_PATH) {
    image.resize(kPathChars);
    length = GetModuleFileNameW(nullptr, image.data(),
                                static_cast<DWORD>(image.size()));
  }
  if (!length || length >= image.size()) return {};
  image.resize(length);
  const auto cli = std::filesystem::path(image).parent_path() / L"ekdys-cli.exe";
  return RegularFile(cli) ? cli : std::filesystem::path{};
}

std::wstring QuotePath(const std::wstring& path) {
  // Quotes are invalid in Windows filenames. Only final backslashes are escaped.
  const auto last = path.find_last_not_of(L'\\');
  const auto trailing = last == std::wstring::npos ? path.size() : path.size() - last - 1;
  return L"\"" + path + std::wstring(trailing, L'\\') + L"\"";
}

CliProcess::~CliProcess() {
  CloseJob();
  if (process_) WaitForSingleObject(process_.get(), INFINITE);
}

CliProcess::LaunchError CliProcess::Launch(const std::filesystem::path& cli,
                                          std::wstring_view arguments) {
  auto command = QuotePath(cli.native()) + L" ";
  command.append(arguments);
  if (command.size() >= kPathChars) {
    return {"prepare CLI arguments", ERROR_FILENAME_EXCED_RANGE};
  }
  const auto fail = [](const char* operation) -> LaunchError {
    return {operation, GetLastError()};
  };
  const auto descriptor = PrivateDescriptor();
  if (!descriptor) return fail("apply pipe security");
  SECURITY_ATTRIBUTES security{sizeof(security), descriptor.get(), FALSE};
  auto stdin_pipe = Pipe::Create(true, security);
  if (!stdin_pipe.client) return fail("create input pipe");
  auto stdout_pipe = Pipe::Create(false, security);
  if (!stdout_pipe.client) return fail("create output pipe");
  SECURITY_ATTRIBUTES inherited{sizeof(inherited), descriptor.get(), TRUE};
  HANDLE diagnostic_read = nullptr;
  HANDLE diagnostic_write = nullptr;
  if (!CreatePipe(&diagnostic_read, &diagnostic_write, &inherited, kPipeBytes)) {
    return fail("create diagnostic pipe");
  }
  Handle diagnostics(diagnostic_read);
  const Handle stderr_pipe(diagnostic_write);
  if (!SetHandleInformation(diagnostics.get(), HANDLE_FLAG_INHERIT, 0)) {
    return fail("protect diagnostic pipe");
  }

  auto job = Own(CreateJobObjectW(nullptr, nullptr));
  JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};
  limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
  if (!job || !SetInformationJobObject(job.get(), JobObjectExtendedLimitInformation,
                                      &limits, sizeof(limits))) {
    return fail("create process job");
  }
  std::array<HANDLE, 3> stdio{stdin_pipe.client.get(), stdout_pipe.client.get(),
                             stderr_pipe.get()};
  HANDLE job_handle = job.get();
  Attributes attributes;
  if (!attributes.Initialize() ||
      !attributes.Set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, stdio.data(), sizeof(stdio)) ||
      !attributes.Set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &job_handle, sizeof(job_handle))) {
    return fail("prepare inherited handles and job");
  }

  STARTUPINFOEXW startup{};
  startup.StartupInfo.cb = sizeof(startup);
  startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
  startup.StartupInfo.hStdInput = stdio[0];
  startup.StartupInfo.hStdOutput = stdio[1];
  startup.StartupInfo.hStdError = stdio[2];
  startup.lpAttributeList = attributes.get();
  PROCESS_INFORMATION process{};
  // Both CLI modes need Winsock's system directory and a writable location
  // for private, delete-on-close package snapshots. Pass only those paths.
  wchar_t windows[MAX_PATH];
  const UINT length = GetSystemWindowsDirectoryW(windows, MAX_PATH);
  if (!length) return fail("read system directory");
  if (length >= MAX_PATH) return {"read system directory", ERROR_INSUFFICIENT_BUFFER};
  std::wstring environment = L"LANG=en_US.UTF-8";
  environment.push_back(L'\0');
  environment.append(L"SystemRoot=").append(windows, length);
  std::error_code error;
  const auto temp = std::filesystem::temp_directory_path(error);
  if (error || !temp.is_absolute()) {
    return {"read temporary directory", error ? static_cast<DWORD>(error.value()) : ERROR_BAD_PATHNAME};
  }
  environment.push_back(L'\0');
  environment.append(L"TEMP=").append(temp.native());
  environment.push_back(L'\0');  // The string's terminator completes the block.
  if (!CreateProcessW(cli.c_str(), command.data(), nullptr, nullptr, TRUE,
                      CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                      environment.data(), cli.parent_path().c_str(), &startup.StartupInfo,
                      &process)) return fail("create bundled CLI process");
  const Handle thread(process.hThread);
  job_ = std::move(job);
  process_ = Own(process.hProcess);
  pid_ = process.dwProcessId;
  input_ = std::move(stdin_pipe.server);
  output_ = std::move(stdout_pipe.server);
  diagnostics_ = std::move(diagnostics);
  return {};
}

bool CliProcess::Exited() const {
  return WaitForSingleObject(process_.get(), 0) == WAIT_OBJECT_0;
}

bool CliProcess::Stop() const {
  return Exited() || TerminateJobObject(job_.get(), EXIT_FAILURE);
}

bool CliProcess::CollectExit(DWORD& code) {
  CloseJob();
  return GetExitCodeProcess(process_.get(), &code) != FALSE;
}
