#ifndef RUNNER_CLIPBOARD_H_
#define RUNNER_CLIPBOARD_H_

#include <flutter/encodable_value.h>
#include <flutter/method_call.h>
#include <flutter/method_result.h>
#include <windows.h>

#include <string>

const char* WriteClipboardText(HWND window, const std::string& text);
const char* ReadClipboardText(HWND window, flutter::EncodableValue& value);

bool HandleAttachmentClipboard(
    HWND window, const flutter::MethodCall<flutter::EncodableValue>& call,
    flutter::MethodResult<flutter::EncodableValue>& result);

#endif  // RUNNER_CLIPBOARD_H_
