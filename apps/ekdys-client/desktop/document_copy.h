#ifndef EKDYS_DESKTOP_DOCUMENT_COPY_H_
#define EKDYS_DESKTOP_DOCUMENT_COPY_H_

#include "bridge_bytes.h"

namespace ekdys {
extern "C" int32_t ekdys_document_copy(Bytes path, Bytes data);

inline const char* WriteDocumentCopy(std::string_view path, Bytes data) {
  switch (ekdys_document_copy(View(path), data)) {
    case 0:
      return nullptr;
    case 1:
      return "document_exists";
    default:
      return "document_unavailable";
  }
}
}  // namespace ekdys
#endif
