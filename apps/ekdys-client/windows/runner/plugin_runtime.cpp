#include "plugin_runtime.h"

#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>

#include <array>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <limits>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "cli_process.h"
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

  const CliProcess::Handle event_;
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
    process.CloseJob();
    read.Cancel(process.output());
    write.Cancel(process.input());
    exit_wait_.Observe(nullptr);
  }

  bool Launch(const std::filesystem::path& cli, const std::wstring& root) {
    if (!read || !write || !exit_wait_) {
      RuntimeDiagnostic("create wait resources", ERROR_NOT_ENOUGH_MEMORY);
      return false;
    }
    const auto error = process.Launch(
        cli, root.empty() ? L"gui-preview" : L"gui " + QuotePath(root));
    if (!error) return true;
    RuntimeDiagnostic(error.operation, error.status);
    return false;
  }

  void Wait(Reply reply) {
    if (exit_reply_) { reply->Error("gui_channel_failed"); return; }
    exit_reply_ = std::move(reply);
    if (process.Exited()) {
      CompleteExit();
    } else {
      exit_wait_.Observe(process.exit_signal());
    }
  }

  void CompleteExit() {
    if (!exit_reply_ || !process.Exited()) return;
    exit_wait_.Observe(nullptr);
    DWORD code;
    auto reply = std::move(exit_reply_);
    if (process.CollectExit(code)) {
      if (code != EXIT_SUCCESS) {
        ReportCliRefusal(process.diagnostics());
        RuntimeDiagnostic("bundled CLI exit", code);
      }
      process.CloseDiagnostics();
      reply->Success(Value(static_cast<int64_t>(code)));
    } else {
      reply->Error("gui_cleanup_failed");
    }
  }

  CliProcess process;
  Transfer read;
  Transfer write;

 private:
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
    child_->read.Complete(child_->process.output());
    child_->write.Complete(child_->process.input());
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
    if (method == "start" || method == "startPreview") {
      const bool preview = method == "startPreview";
      const auto* root = args ? std::get_if<std::string>(args) : nullptr;
      const auto path = !preview && root ? LibraryPath(*root) : std::wstring{};
      const auto cli = BundledCli();
      if ((!preview && path.empty()) || cli.empty() ||
          lease_ == (std::numeric_limits<int64_t>::max)() ||
          !RegularFile(cli.parent_path() / L"ekdys-worker.exe") ||
          (child_ && !child_->process.Exited())) {
        RuntimeDiagnostic("admit launch request", ERROR_INVALID_DATA);
        reply->Error("gui_runtime_unavailable");
        return;
      }
      Complete();
      auto next = std::make_unique<Child>(window_);
      if (!next->Launch(cli, path)) { reply->Error("gui_runtime_unavailable"); return; }
      child_ = std::move(next);
      ++lease_;
      reply->Success(Value(flutter::EncodableList{
          Value(static_cast<int64_t>(child_->process.pid())), Value(lease_)}));
      return;
    }
    const auto* list = args ? std::get_if<flutter::EncodableList>(args) : nullptr;
    if (!child_ || !list || list->size() != 2 ||
        !(std::holds_alternative<int32_t>((*list)[0]) ||
          std::holds_alternative<int64_t>((*list)[0])) ||
        (*list)[0].LongValue() != lease_) {
      reply->Error("gui_channel_failed");
      return;
    }
    const auto& value = (*list)[1];
    if (method == "read" && value.IsNull()) {
      child_->read.Start(child_->process.output(), Bytes(kPipeBytes), std::move(reply));
    } else if (method == "write") {
      const auto* bytes = std::get_if<Bytes>(&value);
      if (!bytes || bytes->empty() || bytes->size() > kWriteBytes ||
          child_->write.pending()) {
        reply->Error("gui_channel_failed");
      } else {
        child_->write.Start(child_->process.input(), *bytes, std::move(reply));
      }
    } else if (method == "finishInput" && value.IsNull() && !child_->write.pending()) {
      child_->process.FinishInput();
      reply->Success();
    } else if (method == "wait" && value.IsNull()) {
      child_->Wait(std::move(reply));
    } else if (method == "stop" && std::holds_alternative<bool>(value) && child_->process.Stop()) {
      reply->Success();
    } else {
      reply->Error("gui_channel_failed");
    }
  }

  const HWND window_;
  flutter::MethodChannel<Value> channel_;
  int64_t lease_ = 0;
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
