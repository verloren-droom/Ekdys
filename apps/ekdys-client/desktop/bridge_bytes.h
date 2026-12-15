#ifndef EKDYS_DESKTOP_BRIDGE_BYTES_H_
#define EKDYS_DESKTOP_BRIDGE_BYTES_H_

#include <cstddef>
#include <cstdint>
#include <string_view>

namespace ekdys {
// Borrowed for the duration of a synchronous bridge call.
struct Bytes {
  const uint8_t* data;
  size_t size;

  std::string_view text() const {
    return {reinterpret_cast<const char*>(data), size};
  }
};

inline Bytes View(std::string_view text) {
  return {reinterpret_cast<const uint8_t*>(text.data()), text.size()};
}
}  // namespace ekdys
#endif
