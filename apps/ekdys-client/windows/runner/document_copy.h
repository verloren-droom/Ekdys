#ifndef EKDYS_WINDOWS_DOCUMENT_COPY_H_
#define EKDYS_WINDOWS_DOCUMENT_COPY_H_

#include <windows.h>
#include <flutter/encodable_value.h>
#include <flutter/method_result.h>

#include <memory>

class DocumentCopy {
 public:
  using Reply = std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>>;
  DocumentCopy();
  ~DocumentCopy();
  void Start(HWND window, const flutter::EncodableValue* args, Reply reply);
  bool HandleMessage(UINT message);
  void Close();

 private:
  struct Work;
  std::unique_ptr<Work> pending_;
};

#endif
