#include "apps/ekdys-client/desktop/account_transport.h"

#include <array>
#include <chrono>
#include <cstdint>
#include <filesystem>
#include <future>
#include <iostream>
#include <string>

namespace {

using ekdys::AccountTransport;
using Status = AccountTransport::Status;
using Operation = AccountTransport::Operation;
using Clock = std::chrono::steady_clock;
using namespace std::chrono_literals;

AccountTransport::Deadline Budget() { return Clock::now() + 3s; }

bool RoundTrip(const std::string& cli, const std::string& binding) {
  auto channel = AccountTransport::Open(cli, Operation::login, binding);
  if (!channel) return false;
  const auto deadline = Budget();
  const std::array<uint8_t, 1> request{42};
  const auto sent = channel->Write(request.data(), request.size(), deadline);
  if (sent.status != Status::ready || sent.count != request.size()) return false;

  std::array<uint8_t, 1> response{};
  const auto received = channel->Read(response.data(), response.size(), deadline);
  return received.status == Status::ready && received.count == response.size() &&
         response == request && channel->Finish(deadline);
}

bool IdleWait(const std::string& cli, const std::string& binding) {
  auto channel = AccountTransport::Open(cli, Operation::login, binding);
  if (!channel) return false;
  channel->Wake();
  if (!channel->WaitForWork()) return false;
  const uint8_t request = 42;
  uint8_t reply = 0;
  return channel->Write(&request, 1, Budget()).count == 1 &&
         channel->Read(&reply, 1, Budget()).count == 1 && reply == request &&
         !channel->WaitForWork() && channel->Finish(Budget());
}

bool CancelRead(const std::string& cli, const std::string& binding) {
  auto channel = AccountTransport::Open(cli, Operation::login, binding);
  if (!channel) return false;
  std::promise<void> started;
  auto reading = std::async(std::launch::async, [&] {
    uint8_t byte;
    started.set_value();
    return channel->Read(&byte, 1, Budget()).status;
  });
  started.get_future().wait();
  channel->Cancel();
  return reading.get() == Status::cancelled && !channel->Finish(Budget());
}

bool ExpireRead(const std::string& cli, const std::string& binding) {
  auto channel = AccountTransport::Open(cli, Operation::login, binding);
  uint8_t byte;
  return channel &&
         channel->Read(&byte, 1, Clock::now() + 30ms).status == Status::expired &&
         !channel->Finish(Clock::now());
}

bool CliAdmitsPrivateTransport(const std::string& cli, const std::string& binding) {
  auto channel = AccountTransport::Open(cli, Operation::login, binding);
  if (!channel) {
    std::cerr << "Installed CLI launch failed\n";
    return false;
  }
  uint8_t byte;
  // With no root frame, the admitted CLI waits. A rejected channel exits
  // without reading input. Send an invalid empty frame once admission is observed.
  auto started = channel->Read(&byte, 1, Clock::now() + 100ms);
  if (started.status != Status::expired) {
    std::cerr << "Installed CLI exited or wrote before receiving a root frame\n";
    return false;
  }
  const auto deadline = Budget();
  const std::array<uint8_t, 36> input = {1};
  for (size_t offset = 0; offset < input.size();) {
    const auto written = channel->Write(input.data() + offset, input.size() - offset, deadline);
    if (written.status != Status::ready || !written.count) return false;
    offset += written.count;
  }
  return channel->Read(&byte, 1, deadline).status == Status::disconnected &&
         !channel->Finish(deadline);
}

}  // namespace

int main(int argc, char** argv) {
  if (argc != 2) return 2;
  const std::string binding(64, 'a');
  const auto sibling =
      std::filesystem::path(argv[0]).parent_path() /
#ifdef _WIN32
      "ekdys-cli.exe";
#else
      "ekdys-cli";
#endif
  const auto path = sibling.u8string();
  const std::string cli(path.begin(), path.end());
  if (AccountTransport::Open(cli, Operation::login, std::string(64, '0'))) {
    std::cerr << "Invalid digest reached process launch\n";
    return 1;
  }
  if (std::string(argv[1]) == "transport") {
    for (const auto& [name, check] : {
        std::pair{"transfer", &RoundTrip},
        std::pair{"idle", &IdleWait},
        std::pair{"cancel", &CancelRead},
        std::pair{"expire", &ExpireRead},
        std::pair{"reuse", &RoundTrip},
    }) {
      std::cout << name << std::endl;
      if (!check(cli, binding)) return 1;
    }
    return 0;
  }
  if (std::string(argv[1]) != "installed") return 2;
  if (!CliAdmitsPrivateTransport(cli, binding)) {
    std::cerr << "Bundled CLI did not accept the private account transport\n";
    return 1;
  }
}
