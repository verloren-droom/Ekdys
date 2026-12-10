#include "plugin_runtime.h"

#include <objbase.h>
#include <sddl.h>

#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>

#include <array>
#include <cstdio>
#include <filesystem>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "utf8.h"

namespace {

using Value = flutter::EncodableValue;
using Reply = std::unique_ptr<flutter::MethodResult<Value>>;
using Bytes = std::vector<uint8_t>;
constexpr UINT kRuntimeReady = WM_APP + 46;
constexpr DWORD kPipeBytes = 64 * 1024;
constexpr size_t kWriteBytes = 256 * 1024;
constexpr size_t kPathChars = 32767;

// Report only fixed operation names and OS codes through the existing standard
// diagnostic stream. The pipe contents and paths never enter this stream.
void RuntimeDiagnostic(const char* operation, DWORD status) {
  HANDLE output = GetStdHandle(STD_ERROR_HANDLE);
  if (!output || output == INVALID_HANDLE_VALUE) return;
  std::array<char, 128> message{};
  const int length = std::snprintf(message.data(), message.size(),
                                   "Ekdys plugin runtime: %s (%lu)\n", operation, status);
  if (length <= 0 || static_cast<size_t>(length) >= message.size()) return;
  DWORD written = 0;
  WriteFile(output, message.data(), static_cast<DWORD>(length), &written, nullptr);
}

void ReportCliRefusal(HANDLE pipe) {
  DWORD available = 0;
  if (!PeekNamedPipe(pipe, nullptr, 0, nullptr, &available, nullptr) ||
      available == 0) return;
  // Rust writes one stable error code before any optional structured report.
  // Only explicitly recognized startup failures leave this private pipe.
  std::array<char, 96> buffer{};
  DWORD count = 0;
  if (!ReadFile(pipe, buffer.data(), static_cast<DWORD>(buffer.size()),
                &count, nullptr)) return;
  auto line = std::string_view(buffer.data(), count);
  line = line.substr(0, line.find_first_of("\r\n"));
  constexpr const char* startup_codes[]{
      "gui_private_pipes_required", "gui_channel_failed",
      "gui_permission_state_unavailable", "plugin_library_unavailable",
      "plugin_library_private_required", "plugin_library_path_invalid",
      "plugin_library_busy", "process_dump_protection_unavailable",
      "worker_executable_unavailable", "gui_pipe_endpoint_query_failed",
      "gui_pipe_endpoint_invalid", "gui_pipe_server_unavailable",
      "gui_pipe_mode_query_failed", "gui_pipe_mode_invalid",
      "gui_pipe_access_query_failed", "gui_pipe_direction_invalid",
      "gui_pipe_settings_query_failed", "gui_pipe_completion_invalid",
      "gui_pipe_parent_invalid"};
  for (const char* code : startup_codes) {
    if (line == code) {
      RuntimeDiagnostic(code, EXIT_FAILURE);
      return;
    }
  }
}

bool LaunchFailed(const char* operation) {
  RuntimeDiagnostic(operation, GetLastError());
  return false;
}

struct CloseHandleDeleter {
  void operator()(HANDLE handle) const { CloseHandle(handle); }
};
using Handle = std::unique_ptr<void, CloseHandleDeleter>;

Handle Own(HANDLE handle) {
  return Handle(handle == INVALID_HANDLE_VALUE ? nullptr : handle);
}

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

std::wstring LibraryPath(const std::string& text) {
  if (text.empty() || text.size() >= kPathChars ||
      text.find('\0') != std::string::npos) return {};
  auto bytes = static_cast<int>(text.size());
  int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(),
                                   bytes, nullptr, 0);
  if (length <= 0) return {};
  std::wstring path(length, L'\0');
  if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(), bytes,
                           path.data(), length) ||
      path.find(L'"') != std::wstring::npos ||
      !std::filesystem::path(path).is_absolute()) return {};
  return path;
}

std::wstring QuotePath(const std::wstring& path) {
  // Quotes are invalid in Windows filenames. Only final backslashes are escaped.
  const auto last = path.find_last_not_of(L'\\');
  const auto trailing = last == std::wstring::npos ? path.size() : path.size() - last - 1;
  return L"\"" + path + std::wstring(trailing, L'\\') + L"\"";
}

using Descriptor = std::unique_ptr<void, decltype(&LocalFree)>;

Descriptor PrivateDescriptor() {
  HANDLE raw_token = nullptr;
  if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw_token)) {
    return {nullptr, LocalFree};
  }
  const Handle token(raw_token);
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
  const auto rules = std::wstring(L"D:P(A;;GA;;;") + sid.get() + L")";
  PSECURITY_DESCRIPTOR descriptor = nullptr;
  if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
          rules.c_str(), SDDL_REVISION_1, &descriptor, nullptr)) {
    return {nullptr, LocalFree};
  }
  return {descriptor, LocalFree};
}

struct Pipe {
  Handle server;
  Handle client;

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
                                      FILE_READ_ATTRIBUTES,
                                  0, &inherited, OPEN_EXISTING,
                                  FILE_FLAG_OVERLAPPED, nullptr));
    if (!client) return {};
    // Confirm the server sees the connection before transferring its client
    // handle. CreateFile has already attached it, so no wait is needed.
    OVERLAPPED connection{};
    Handle connected(CreateEventW(nullptr, TRUE, FALSE, nullptr));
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

// Thread-pool callbacks only wake the window. The window owns the operations
// and supplies all Flutter replies, even when an old wake arrives after restart.
class WindowWait {
 public:
  explicit WindowWait(HWND window) : wait_(CreateThreadpoolWait(Wake, window, nullptr)) {}
  ~WindowWait() {
    if (!wait_) return;
    Observe(nullptr);
    WaitForThreadpoolWaitCallbacks(wait_, TRUE);
    CloseThreadpoolWait(wait_);
  }
  explicit operator bool() const { return wait_ != nullptr; }
  void Observe(HANDLE handle) {
    if (wait_) SetThreadpoolWait(wait_, handle, nullptr);
  }

 private:
  static void CALLBACK Wake(PTP_CALLBACK_INSTANCE, void* window, PTP_WAIT, TP_WAIT_RESULT) {
    PostMessageW(static_cast<HWND>(window), kRuntimeReady, 0, 0);
  }
  PTP_WAIT const wait_;
};

bool PipeEof(DWORD error) {
  return error == ERROR_BROKEN_PIPE || error == ERROR_HANDLE_EOF ||
         error == ERROR_PIPE_NOT_CONNECTED || error == ERROR_NO_DATA;
}

class Transfer {
 public:
  Transfer(HWND window, bool reading)
      : event_(CreateEventW(nullptr, TRUE, FALSE, nullptr)), wait_(window), reading_(reading) {}
  explicit operator bool() const { return event_ && wait_; }
  bool pending() const { return reply_ != nullptr; }

  void Start(HANDLE pipe, Bytes bytes, Reply reply) {
    if (pending() || (!pipe && !reading_)) {
      reply->Error("gui_channel_failed");
      return;
    }
    if (!pipe) { reply->Success(); return; }
    ResetEvent(event_.get());
    operation_ = {};
    operation_.hEvent = event_.get();
    buffer_ = std::move(bytes);
    reply_ = std::move(reply);
    const auto size = static_cast<DWORD>(buffer_.size());
    DWORD count = 0;
    const BOOL done = reading_
        ? ReadFile(pipe, buffer_.data(), size, &count, &operation_)
        : WriteFile(pipe, buffer_.data(), size, &count, &operation_);
    const auto error = done ? ERROR_SUCCESS : GetLastError();
    if (error == ERROR_IO_PENDING) {
      wait_.Observe(event_.get());
    } else {
      Finish(count, error);
    }
  }

  void Complete(HANDLE pipe) {
    if (!pending() || WaitForSingleObject(event_.get(), 0) != WAIT_OBJECT_0) return;
    DWORD count = 0;
    BOOL done = GetOverlappedResult(pipe, &operation_, &count, FALSE);
    Finish(count, done ? ERROR_SUCCESS : GetLastError());
  }

  void Cancel(HANDLE pipe) {
    if (!pending()) return;
    wait_.Observe(nullptr);
    CancelIoEx(pipe, &operation_);
    DWORD count = 0;
    // A cancelled operation still borrows its OVERLAPPED and buffer until terminal.
    GetOverlappedResult(pipe, &operation_, &count, TRUE);
    reply_.reset();
    buffer_.clear();
  }

 private:
  void Finish(DWORD count, DWORD error) {
    wait_.Observe(nullptr);
    auto reply = std::move(reply_);
    auto bytes = std::move(buffer_);
    if (reading_ && (PipeEof(error) || (error == ERROR_SUCCESS && !count))) {
      reply->Success();
    } else if (error != ERROR_SUCCESS || (reading_ ? count > bytes.size()
                                                   : count != bytes.size())) {
      reply->Error("gui_channel_failed");
    } else if (reading_) {
      bytes.resize(count);
      reply->Success(Value(std::move(bytes)));
    } else {
      reply->Success();
    }
  }

  const Handle event_;
  WindowWait wait_;
  const bool reading_;
  OVERLAPPED operation_{};
  Bytes buffer_;
  Reply reply_;
};

class Child {
 public:
  explicit Child(HWND window) : read(window, true), write(window, false), exit_wait_(window) {}
  ~Child() {
    job_.reset();
    read.Cancel(output.get());
    write.Cancel(input.get());
    exit_wait_.Observe(nullptr);
    if (process_) WaitForSingleObject(process_.get(), INFINITE);
  }

  bool Launch(const std::filesystem::path& cli, const std::wstring& root) {
    if (!read || !write || !exit_wait_) return LaunchFailed("create wait resources");
    const auto descriptor = PrivateDescriptor();
    if (!descriptor) return LaunchFailed("apply pipe security");
    SECURITY_ATTRIBUTES security{sizeof(security), descriptor.get(), FALSE};
    auto stdin_pipe = Pipe::Create(true, security);
    if (!stdin_pipe.client) return LaunchFailed("create input pipe");
    auto stdout_pipe = Pipe::Create(false, security);
    if (!stdout_pipe.client) return LaunchFailed("create output pipe");
    SECURITY_ATTRIBUTES inherited{sizeof(inherited), descriptor.get(), TRUE};
    HANDLE diagnostic_read = nullptr;
    HANDLE diagnostic_write = nullptr;
    if (!CreatePipe(&diagnostic_read, &diagnostic_write, &inherited, kPipeBytes)) {
      return LaunchFailed("create diagnostic pipe");
    }
    Handle diagnostics(diagnostic_read);
    const Handle stderr_pipe(diagnostic_write);
    if (!SetHandleInformation(diagnostics.get(), HANDLE_FLAG_INHERIT, 0)) {
      return LaunchFailed("protect diagnostic pipe");
    }

    job_ = Own(CreateJobObjectW(nullptr, nullptr));
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits{};
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if (!job_ || !SetInformationJobObject(job_.get(), JobObjectExtendedLimitInformation,
                                         &limits, sizeof(limits))) return LaunchFailed("create process job");
    std::array<HANDLE, 3> stdio{stdin_pipe.client.get(), stdout_pipe.client.get(),
                               stderr_pipe.get()};
    HANDLE job = job_.get();
    Attributes attributes;
    if (!attributes.Initialize() ||
        !attributes.Set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, stdio.data(), sizeof(stdio)) ||
        !attributes.Set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &job, sizeof(job))) {
      return LaunchFailed("prepare inherited handles and job");
    }

    STARTUPINFOEXW startup{};
    startup.StartupInfo.cb = sizeof(startup);
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = stdio[0];
    startup.StartupInfo.hStdOutput = stdio[1];
    startup.StartupInfo.hStdError = stdio[2];
    startup.lpAttributeList = attributes.get();
    PROCESS_INFORMATION process{};
    auto command = QuotePath(cli.native()) + L" gui " + QuotePath(root);
    if (command.size() >= kPathChars) return false;
    wchar_t environment[] = L"LANG=en_US.UTF-8\0";
    if (!CreateProcessW(cli.c_str(), command.data(), nullptr, nullptr, TRUE,
                        CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                        environment, cli.parent_path().c_str(), &startup.StartupInfo,
                        &process)) return LaunchFailed("create bundled CLI process");
    const Handle thread(process.hThread);
    process_ = Own(process.hProcess);
    pid = process.dwProcessId;
    input = std::move(stdin_pipe.server);
    output = std::move(stdout_pipe.server);
    diagnostics_ = std::move(diagnostics);
    return true;
  }

  bool Exited() const { return WaitForSingleObject(process_.get(), 0) == WAIT_OBJECT_0; }
  bool Stop() const { return Exited() || TerminateJobObject(job_.get(), EXIT_FAILURE); }

  void Wait(Reply reply) {
    if (exit_reply_) { reply->Error("gui_channel_failed"); return; }
    exit_reply_ = std::move(reply);
    if (Exited()) {
      CompleteExit();
    } else {
      exit_wait_.Observe(process_.get());
    }
  }

  void CompleteExit() {
    if (!exit_reply_ || !Exited()) return;
    exit_wait_.Observe(nullptr);
    job_.reset();
    DWORD code;
    auto reply = std::move(exit_reply_);
    if (GetExitCodeProcess(process_.get(), &code)) {
      if (code != EXIT_SUCCESS) {
        ReportCliRefusal(diagnostics_.get());
        RuntimeDiagnostic("bundled CLI exit", code);
      }
      diagnostics_.reset();
      reply->Success(Value(static_cast<int64_t>(code)));
    } else {
      reply->Error("gui_cleanup_failed");
    }
  }

  DWORD pid = 0;
  Handle input;
  Handle output;
  Transfer read;
  Transfer write;

 private:
  Handle job_;
  Handle process_;
  Handle diagnostics_;
  WindowWait exit_wait_;
  Reply exit_reply_;
};

}  // namespace

class PluginRuntime::State {
 public:
  State(HWND window, flutter::BinaryMessenger* messenger)
      : window_(window), channel_(messenger, "app.ekdys/plugin-runtime",
                                 &flutter::StandardMethodCodec::GetInstance()) {
    channel_.SetMethodCallHandler([this](const auto& call, auto reply) {
      HandleCall(call, std::move(reply));
    });
  }
  ~State() { channel_.SetMethodCallHandler(nullptr); }

  void Complete() {
    if (!child_) return;
    child_->read.Complete(child_->output.get());
    child_->write.Complete(child_->input.get());
    child_->CompleteExit();
  }

 private:
  void HandleCall(const flutter::MethodCall<Value>& call, Reply reply) {
    const auto& method = call.method_name();
    if (method == "launchInfo") {
      const auto path = Utf8FromUtf16(BundledCli().c_str());
      if (path.empty()) {
        RuntimeDiagnostic("discover bundled CLI", ERROR_FILE_NOT_FOUND);
        reply->Error("gui_runtime_unavailable");
        return;
      }
      reply->Success(Value(flutter::EncodableList{Value(path), Value("owned")}));
      return;
    }
    const auto* args = call.arguments();
    if (method == "start") {
      const auto* root = args ? std::get_if<std::string>(args) : nullptr;
      const auto path = root ? LibraryPath(*root) : std::wstring{};
      const auto cli = BundledCli();
      if (path.empty() || cli.empty() ||
          !RegularFile(cli.parent_path() / L"ekdys-worker.exe") ||
          (child_ && !child_->Exited())) {
        RuntimeDiagnostic("admit launch request", ERROR_INVALID_DATA);
        reply->Error("gui_runtime_unavailable");
        return;
      }
      Complete();
      auto next = std::make_unique<Child>(window_);
      if (!next->Launch(cli, path)) { reply->Error("gui_runtime_unavailable"); return; }
      child_ = std::move(next);
      reply->Success(Value(static_cast<int64_t>(child_->pid)));
      return;
    }
    const auto* list = args ? std::get_if<flutter::EncodableList>(args) : nullptr;
    if (!child_ || !list || list->size() != 2 ||
        !(std::holds_alternative<int32_t>((*list)[0]) ||
          std::holds_alternative<int64_t>((*list)[0])) ||
        (*list)[0].LongValue() != child_->pid) {
      reply->Error("gui_channel_failed");
      return;
    }
    const auto& value = (*list)[1];
    if (method == "read" && value.IsNull()) {
      child_->read.Start(child_->output.get(), Bytes(kPipeBytes), std::move(reply));
    } else if (method == "write") {
      const auto* bytes = std::get_if<Bytes>(&value);
      if (!bytes || bytes->empty() || bytes->size() > kWriteBytes ||
          child_->write.pending()) {
        reply->Error("gui_channel_failed");
      } else {
        child_->write.Start(child_->input.get(), *bytes, std::move(reply));
      }
    } else if (method == "finishInput" && value.IsNull() && !child_->write.pending()) {
      child_->input.reset();
      reply->Success();
    } else if (method == "wait" && value.IsNull()) {
      child_->Wait(std::move(reply));
    } else if (method == "stop" && std::holds_alternative<bool>(value) && child_->Stop()) {
      reply->Success();
    } else {
      reply->Error("gui_channel_failed");
    }
  }

  const HWND window_;
  flutter::MethodChannel<Value> channel_;
  std::unique_ptr<Child> child_;
};

PluginRuntime::PluginRuntime(HWND window, flutter::BinaryMessenger* messenger)
    : state_(std::make_unique<State>(window, messenger)) {}

PluginRuntime::~PluginRuntime() = default;

bool PluginRuntime::HandleMessage(UINT message) {
  if (message != kRuntimeReady) return false;
  state_->Complete();
  return true;
}
