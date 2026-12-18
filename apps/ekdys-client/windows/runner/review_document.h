#ifndef EKDYS_WINDOWS_REVIEW_DOCUMENT_H_
#define EKDYS_WINDOWS_REVIEW_DOCUMENT_H_

#include <windows.h>
#include <flutter/encodable_value.h>
#include <flutter/method_result.h>

#include <memory>

class ReviewDocument {
 public:
  using Reply = std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>>;
  ReviewDocument();
  ~ReviewDocument();
  void Start(HWND window, const std::string& method, const flutter::EncodableValue* args, Reply reply);
  bool HandleMessage(UINT message);
  void Close();

 private:
  struct Work;
  std::unique_ptr<Work> pending_;
};

#endif
