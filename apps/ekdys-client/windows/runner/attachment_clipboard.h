#ifndef RUNNER_ATTACHMENT_CLIPBOARD_H_
#define RUNNER_ATTACHMENT_CLIPBOARD_H_

#include <flutter/encodable_value.h>
#include <flutter/method_call.h>
#include <flutter/method_result.h>
#include <windows.h>

bool HandleAttachmentClipboard(
    HWND window, const flutter::MethodCall<flutter::EncodableValue>& call,
    flutter::MethodResult<flutter::EncodableValue>& result);

#endif  // RUNNER_ATTACHMENT_CLIPBOARD_H_
