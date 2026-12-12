#ifndef EKDYS_WINDOWS_CLI_PROCESS_H_
#define EKDYS_WINDOWS_CLI_PROCESS_H_

#include <windows.h>

#include <filesystem>
#include <memory>
#include <string>
#include <string_view>

bool RegularFile(const std::filesystem::path& path);
std::filesystem::path BundledCli();
std::wstring QuotePath(const std::wstring& path);

// Owns the direct child, its job and the runner ends of its private pipes.
// The caller must cancel and reap its outstanding I/O before destroying it.
class CliProcess {
 public:
  struct CloseHandleDeleter {
    void operator()(HANDLE handle) const { CloseHandle(handle); }
  };
  using Handle = std::unique_ptr<void, CloseHandleDeleter>;

  struct LaunchError {
    const char* operation = nullptr;
    DWORD status = ERROR_SUCCESS;
    explicit operator bool() const { return operation != nullptr; }
  };

  CliProcess() = default;
  ~CliProcess();
  // Arguments are composed by the native caller from a fixed command and
  // nonsecret selectors. Credentials belong to the inherited channel.
  LaunchError Launch(const std::filesystem::path& cli,
                     std::wstring_view arguments);
  bool Exited() const;
  bool Stop() const;
  bool CollectExit(DWORD& code);
  void CloseJob() { job_.reset(); }
  DWORD pid() const { return pid_; }
  HANDLE exit_signal() const { return process_.get(); }
  HANDLE input() const { return input_.get(); }
  HANDLE output() const { return output_.get(); }
  HANDLE diagnostics() const { return diagnostics_.get(); }
  void FinishInput() { input_.reset(); }
  void CloseDiagnostics() { diagnostics_.reset(); }

 private:
  DWORD pid_ = 0;
  Handle process_;
  Handle job_;
  Handle input_;
  Handle output_;
  Handle diagnostics_;
};

#endif  // EKDYS_WINDOWS_CLI_PROCESS_H_
