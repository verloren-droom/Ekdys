#include <cstdio>

#ifdef _WIN32
#include <windows.h>
#else
#include <cerrno>
#include <sys/socket.h>
#include <unistd.h>
#endif

int main() {
  unsigned char byte;
#ifdef _WIN32
  const HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
  const HANDLE output = GetStdHandle(STD_OUTPUT_HANDLE);
  const HANDLE event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
  if (!event) return 1;
  OVERLAPPED operation{};
  operation.hEvent = event;
  DWORD count = 0;
  const auto transfer = [&](HANDLE pipe, bool read) {
    BOOL result = read ? ReadFile(pipe, &byte, 1, &count, &operation)
                       : WriteFile(pipe, &byte, 1, &count, &operation);
    if (!result && GetLastError() == ERROR_IO_PENDING) {
      result = GetOverlappedResult(pipe, &operation, &count, TRUE);
    }
    return result && count == 1;
  };
  bool ready = transfer(input, true);
  if (ready) {
    ResetEvent(event);
    operation = {};
    operation.hEvent = event;
    ready = transfer(output, false);
  }
  CloseHandle(event);
  return ready ? 0 : 1;
#else
  ssize_t read;
  do {
    read = recv(STDIN_FILENO, &byte, 1, 0);
  } while (read < 0 && errno == EINTR);
  if (read != 1) return 1;
  ssize_t written;
  do {
    written = send(STDIN_FILENO, &byte, 1, 0);
  } while (written < 0 && errno == EINTR);
  return written == 1 ? 0 : 1;
#endif
}
