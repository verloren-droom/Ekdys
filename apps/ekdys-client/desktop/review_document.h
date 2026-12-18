#ifndef EKDYS_DESKTOP_REVIEW_DOCUMENT_H_
#define EKDYS_DESKTOP_REVIEW_DOCUMENT_H_

#include "bridge_bytes.h"
#include <string>
#include <vector>

namespace ekdys {
extern "C" int32_t ekdys_document_copy(Bytes path, Bytes data);
extern "C" int32_t ekdys_document_review(Bytes path, Bytes revision, Bytes data,
                                         void* context, void (*deliver)(void*, Bytes, Bytes));

struct DocumentResult {
  std::string revision;
  std::vector<uint8_t> snapshot;
  const char* error = nullptr;

  void Run(std::string_view path, std::string_view expected, Bytes data) {
    if (data.size && expected.empty()) {
      const auto status = ekdys_document_copy(View(path), data);
      if (status) error = status == 1 ? "document_exists" : "document_unavailable";
      return;
    }
    auto deliver = [](void* context, Bytes next, Bytes contents) {
      auto& result = *static_cast<DocumentResult*>(context);
      result.revision = next.text();
      if (contents.size) {
        result.snapshot.assign(contents.data, contents.data + contents.size);
      }
    };
    switch (ekdys_document_review(View(path), View(expected), data, this, deliver)) {
      case 0: return;
      case 1: error = "document_changed"; return;
      case 2: error = "document_unknown"; return;
      default: error = "document_unavailable";
    }
  }

  ~DocumentResult() {
    volatile uint8_t* bytes = snapshot.data();
    for (size_t i = 0; i < snapshot.size(); ++i) bytes[i] = 0;
  }
};
}  // namespace ekdys
#endif
