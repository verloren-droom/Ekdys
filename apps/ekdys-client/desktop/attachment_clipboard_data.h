#pragma once

#include <cstddef>
#include <cstdint>
#include <cstring>

namespace attachment_clipboard {

constexpr size_t kAttachmentLimit = 512 * 1024;
constexpr size_t kImageLimit = 2 * 1024 * 1024;
constexpr size_t kNameLimit = 64;
constexpr size_t kHeaderSize = sizeof(uint32_t) * 2;

struct Attachment {
  const uint8_t* bytes;
  size_t size;
  const char* name;
  size_t name_size;
};

inline void WriteSize(uint8_t* target, size_t size) {
  for (size_t index = 0; index < sizeof(uint32_t); ++index) {
    target[index] = static_cast<uint8_t>(size >> (index * 8));
  }
}

inline uint32_t ReadSize(const uint8_t* source) {
  uint32_t size = 0;
  for (size_t index = 0; index < sizeof(size); ++index) {
    size |= static_cast<uint32_t>(source[index]) << (index * 8);
  }
  return size;
}

inline size_t EncodedSize(const Attachment& attachment) {
  return kHeaderSize + attachment.size + attachment.name_size;
}

inline void Encode(uint8_t* target, const Attachment& attachment) {
  WriteSize(target, attachment.size);
  WriteSize(target + sizeof(uint32_t), attachment.name_size);
  std::memcpy(target + kHeaderSize, attachment.bytes, attachment.size);
  if (attachment.name_size) {
    std::memcpy(target + kHeaderSize + attachment.size, attachment.name,
                attachment.name_size);
  }
}

inline bool Decode(const uint8_t* source, size_t size, Attachment& attachment,
                   size_t padding = 0) {
  if (!source || size <= kHeaderSize ||
      size > kHeaderSize + kAttachmentLimit + kNameLimit + padding) {
    return false;
  }
  const size_t count = ReadSize(source);
  const size_t name_size = ReadSize(source + sizeof(uint32_t));
  if (count == 0 || count > kAttachmentLimit || name_size > kNameLimit) {
    return false;
  }
  const size_t used = kHeaderSize + count + name_size;
  if (used > size || size - used > padding) return false;
  attachment = {source + kHeaderSize, count,
                reinterpret_cast<const char*>(source + kHeaderSize + count),
                name_size};
  return true;
}

}  // namespace attachment_clipboard
