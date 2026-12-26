#include "../../desktop/account_transport.h"

#include <gio/gio.h>
#include <sys/socket.h>
#include <unistd.h>

#include <utility>

namespace ekdys {
namespace {

using Status = AccountTransport::Status;
using Deadline = AccountTransport::Deadline;
using Transfer = AccountTransport::Transfer;

Status SocketError(const GError* error) {
  if (g_error_matches(error, G_IO_ERROR, G_IO_ERROR_TIMED_OUT)) return Status::expired;
  if (g_error_matches(error, G_IO_ERROR, G_IO_ERROR_CANCELLED)) return Status::cancelled;
  if (g_error_matches(error, G_IO_ERROR, G_IO_ERROR_BROKEN_PIPE)) return Status::disconnected;
  return Status::failed;
}

struct ExitWait {
  GMainLoop* loop;
  GCancellable* deadline;
  bool success = false;

  static void Complete(GObject* child, GAsyncResult* result, gpointer data) {
    auto& wait = *static_cast<ExitWait*>(data);
    wait.success = g_subprocess_wait_check_finish(G_SUBPROCESS(child), result, nullptr);
    g_main_loop_quit(wait.loop);
  }

  static gboolean Expire(gpointer data) {
    g_cancellable_cancel(G_CANCELLABLE(data));
    return G_SOURCE_REMOVE;
  }

  static void Cancelled(GCancellable*, gpointer data) {
    g_cancellable_cancel(G_CANCELLABLE(data));
  }
};

}  // namespace

class AccountTransport::State {
 public:
  ~State() {
    Stop();
    g_clear_object(&socket);
    g_object_unref(cancelled);
    g_object_unref(wake);
  }

  void Stop() {
    if (!child) return;
    g_subprocess_force_exit(child);
    g_subprocess_wait(child, nullptr, nullptr);
    g_clear_object(&child);
  }

  Transfer Run(uint8_t* read, const uint8_t* write, size_t size, Deadline deadline) {
    while (true) {
      const auto remaining = std::chrono::ceil<std::chrono::microseconds>(
          deadline - std::chrono::steady_clock::now());
      if (remaining.count() <= 0) return {Status::expired, 0};
      g_autoptr(GError) error = nullptr;
      if (!g_socket_condition_timed_wait(socket, read ? G_IO_IN : G_IO_OUT,
                                         remaining.count(), cancelled, &error)) {
        return {SocketError(error), 0};
      }
      const gssize count = read
          ? g_socket_receive(socket, reinterpret_cast<char*>(read), size, cancelled, &error)
          : g_socket_send(socket, reinterpret_cast<const char*>(write), size, cancelled, &error);
      if (count > 0) return {Status::ready, static_cast<size_t>(count)};
      if (count == 0) return {Status::disconnected, 0};
      if (!g_error_matches(error, G_IO_ERROR, G_IO_ERROR_WOULD_BLOCK)) {
        return {SocketError(error), 0};
      }
    }
  }

  GSubprocess* child = nullptr;
  GSocket* socket = nullptr;
  GCancellable* const wake = g_cancellable_new();
  GCancellable* const cancelled = g_cancellable_new();
};

AccountTransport::AccountTransport(std::unique_ptr<State> state)
    : state_(std::move(state)) {}
AccountTransport::~AccountTransport() = default;

std::unique_ptr<AccountTransport> AccountTransport::Open(
    const std::string& cli, Operation operation, const std::string& digest) {
  const auto* command = AccountCommand(operation);
  if (!command || !AccountBinding(digest) || cli.empty() || cli.front() != '/'
      || cli.find('\0') != std::string::npos) return nullptr;

  auto state = std::make_unique<State>();
  int pair[2];
  if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, pair) != 0) return nullptr;
  g_autoptr(GSubprocessLauncher) launcher = g_subprocess_launcher_new(
      static_cast<GSubprocessFlags>(G_SUBPROCESS_FLAGS_STDOUT_SILENCE |
                                    G_SUBPROCESS_FLAGS_STDERR_SILENCE));
  g_subprocess_launcher_take_stdin_fd(launcher, pair[1]);
  state->socket = g_socket_new_from_fd(pair[0], nullptr);
  if (!state->socket) {
    close(pair[0]);
    return nullptr;
  }
  g_socket_set_blocking(state->socket, FALSE);
  gchar lang[] = "LANG=en_US.UTF-8";
  gchar* environment[] = {lang, nullptr};
  g_subprocess_launcher_set_environ(launcher, environment);
  const gchar* temp = g_get_tmp_dir();
  if (!g_path_is_absolute(temp)) return nullptr;
  g_subprocess_launcher_setenv(launcher, "TMPDIR", temp, TRUE);
  const gchar* args[] = {cli.c_str(), "server", command, digest.c_str(), nullptr};
  state->child = g_subprocess_launcher_spawnv(launcher, args, nullptr);
  g_clear_object(&launcher);
  if (!state->child) return nullptr;
  return std::unique_ptr<AccountTransport>(new AccountTransport(std::move(state)));
}

Transfer AccountTransport::Read(uint8_t* bytes, size_t size, Deadline deadline) {
  return size ? state_->Run(bytes, nullptr, size, deadline) : Transfer{Status::ready, 0};
}

Transfer AccountTransport::Write(const uint8_t* bytes, size_t size, Deadline deadline) {
  return size ? state_->Run(nullptr, bytes, size, deadline) : Transfer{Status::ready, 0};
}

bool AccountTransport::WaitForWork() {
  // No unsolicited data is valid between authenticated commands. A readable
  // socket also signals EOF, including a child that exited while we were idle.
  g_autoptr(GError) error = nullptr;
  g_socket_condition_wait(state_->socket, G_IO_IN, state_->wake, &error);
  const bool work = g_error_matches(error, G_IO_ERROR, G_IO_ERROR_CANCELLED);
  g_cancellable_reset(state_->wake);
  return work;
}

void AccountTransport::Wake() {
  g_cancellable_cancel(state_->wake);
}

void AccountTransport::Cancel() {
  Wake();
  g_cancellable_cancel(state_->cancelled);
  // Closing or recycling the descriptor while the worker is using it would race.
  // Shutdown wakes the CLI and leaves ownership with the worker.
  g_socket_shutdown(state_->socket, TRUE, TRUE, nullptr);
}

bool AccountTransport::Finish(Deadline deadline) {
  if (!state_->child) return false;
  const auto remaining = std::chrono::ceil<std::chrono::microseconds>(
      deadline - std::chrono::steady_clock::now()).count();
  if (remaining <= 0 || g_cancellable_is_cancelled(state_->cancelled)) {
    state_->Stop();
    return false;
  }
  g_autoptr(GMainContext) context = g_main_context_new();
  g_autoptr(GMainLoop) loop = g_main_loop_new(context, FALSE);
  g_autoptr(GCancellable) expires = g_cancellable_new();
  ExitWait wait{loop, expires};
  // Use the original monotonic deadline, rounded up to the GLib microsecond.
  g_autoptr(GSource) timer = g_timeout_source_new(0);
  g_source_set_ready_time(timer, g_get_monotonic_time() + remaining);
  g_source_set_callback(timer, ExitWait::Expire, expires, nullptr);
  g_source_attach(timer, context);

  const gulong cancel = g_cancellable_connect(state_->cancelled,
      G_CALLBACK(ExitWait::Cancelled), expires, nullptr);
  g_main_context_push_thread_default(context);
  g_subprocess_wait_check_async(state_->child, expires, ExitWait::Complete, &wait);
  g_main_loop_run(loop);
  g_main_context_pop_thread_default(context);
  g_cancellable_disconnect(state_->cancelled, cancel);
  g_source_destroy(timer);

  if (wait.success) g_clear_object(&state_->child);
  else state_->Stop();
  return wait.success;
}

}  // namespace ekdys
