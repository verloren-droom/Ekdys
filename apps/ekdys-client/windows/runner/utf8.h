#ifndef EKDYS_WINDOWS_UTF8_H_
#define EKDYS_WINDOWS_UTF8_H_

#include <string>

// Convert a null-terminated UTF-16 string. An invalid input returns an empty string.
std::string Utf8FromUtf16(const wchar_t* utf16_string);

std::wstring Utf16FromUtf8(const std::string& text);

#endif  // EKDYS_WINDOWS_UTF8_H_
