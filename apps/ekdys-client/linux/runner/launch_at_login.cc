#include "launch_at_login.h"

#include <fcntl.h>
#include <glib.h>
#include <stdio.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>

#include <array>
#include <cerrno>
#include <cstring>
#include <string>

namespace {

constexpr char kEntryName[] = "app.ekdys.client.desktop";
constexpr size_t kEntryLimit = 8192;

struct Descriptor {
  explicit Descriptor(int value) : value(value) {}
  ~Descriptor() {
    if (value >= 0) close(value);
  }
  Descriptor(const Descriptor&) = delete;
  Descriptor& operator=(const Descriptor&) = delete;
  const int value;
};

enum class Status { Disabled, Enabled, Conflict, Unavailable };

const char* Name(Status status) {
  switch (status) {
    case Status::Disabled:
      return "disabled";
    case Status::Enabled:
      return "enabled";
    case Status::Conflict:
      return "conflict";
    case Status::Unavailable:
      return "unavailable";
  }
  return "unavailable";
}

std::string Entry(const char* executable) {
  if (!executable || !g_path_is_absolute(executable) ||
      !g_utf8_validate(executable, -1, nullptr) ||
      !g_file_test(executable, G_FILE_TEST_IS_REGULAR) ||
      access(executable, X_OK) != 0) {
    return {};
  }
  std::string command = "\"";
  for (const char* character = executable; *character; ++character) {
    const auto value = static_cast<unsigned char>(*character);
    // In Exec, percent denotes a field code. A control character cannot be
    // part of the launch command. Refuse these paths before writing anything.
    if (value < 32 || value == 127 || value == '%') return {};
    if (value == '"' || value == '`' || value == '$' || value == '\\')
      command += '\\';
    command += *character;
  }
  command += '"';
  g_autoptr(GKeyFile) key = g_key_file_new();
  g_key_file_set_string(key, "Desktop Entry", "Type", "Application");
  g_key_file_set_string(key, "Desktop Entry", "Name", "Ekdys");
  g_key_file_set_string(key, "Desktop Entry", "Exec", command.c_str());
  g_autofree gchar* bytes = g_key_file_to_data(key, nullptr, nullptr);
  return bytes && std::strlen(bytes) < kEntryLimit ? bytes : "";
}

Status Read(int directory, const std::string& entry) {
  const Descriptor file(openat(directory, kEntryName,
                               O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK));
  if (file.value < 0) {
    if (errno == ENOENT) return Status::Disabled;
    return errno == ELOOP ? Status::Conflict : Status::Unavailable;
  }
  struct stat info{};
  if (fstat(file.value, &info) != 0) return Status::Unavailable;
  if (!S_ISREG(info.st_mode) || info.st_uid != geteuid() ||
      info.st_nlink != 1 || (info.st_mode & 022) ||
      info.st_size != static_cast<off_t>(entry.size())) {
    return Status::Conflict;
  }
  std::array<char, kEntryLimit> data;
  size_t length = 0;
  while (length <= entry.size()) {
    const auto count =
        read(file.value, data.data() + length, entry.size() + 1 - length);
    if (count == 0) break;
    if (count < 0) {
      if (errno == EINTR) continue;
      return Status::Unavailable;
    }
    length += static_cast<size_t>(count);
  }
  return length == entry.size() &&
                 std::memcmp(data.data(), entry.data(), length) == 0
             ? Status::Enabled
             : Status::Conflict;
}

bool Publish(int directory, const std::string& entry) {
  g_autofree gchar* uuid = g_uuid_string_random();
  const std::string pending = ".app.ekdys.client-" + std::string(uuid);
  const Descriptor file(
      openat(directory, pending.c_str(),
             O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600));
  if (file.value < 0) return false;
  size_t written = 0;
  while (written < entry.size()) {
    const auto count =
        write(file.value, entry.data() + written, entry.size() - written);
    if (count < 0 && errno == EINTR) continue;
    if (count <= 0) break;
    written += static_cast<size_t>(count);
  }
  if (written == entry.size() && fsync(file.value) == 0 &&
      renameat2(directory, pending.c_str(), directory, kEntryName,
                RENAME_NOREPLACE) == 0) {
    return fsync(directory) == 0;
  }
  unlinkat(directory, pending.c_str(), 0);
  return false;
}

}  // namespace

const char* launch_at_login(const char* config_home, const char* executable,
                            const bool* enabled) {
  const auto entry = Entry(executable);
  if (entry.empty() || !config_home || !g_path_is_absolute(config_home))
    return "unavailable";
  g_autofree gchar* path = g_build_filename(config_home, "autostart", nullptr);
  if (enabled && *enabled && g_mkdir_with_parents(path, 0700) != 0)
    return "unavailable";
  const Descriptor directory(
      open(path, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW));
  if (directory.value < 0) return errno == ENOENT ? "disabled" : "unavailable";
  struct stat info{};
  if (fstat(directory.value, &info) != 0 || info.st_uid != geteuid() ||
      (info.st_mode & 022)) {
    return "unavailable";
  }
  if (enabled && flock(directory.value, LOCK_EX | LOCK_NB) != 0)
    return "unavailable";
  const auto status = Read(directory.value, entry);
  if (!enabled || status == Status::Conflict || status == Status::Unavailable ||
      (status == Status::Enabled) == *enabled)
    return Name(status);
  const bool changed = *enabled
                           ? Publish(directory.value, entry)
                           : unlinkat(directory.value, kEntryName, 0) == 0 &&
                                 fsync(directory.value) == 0;
  return changed ? Name(Read(directory.value, entry)) : "unavailable";
}
