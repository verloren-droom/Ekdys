#ifndef EKDYS_DESKTOP_FILE_DROP_TYPES_H_
#define EKDYS_DESKTOP_FILE_DROP_TYPES_H_

#include <algorithm>
#include <cstddef>
#include <string>

namespace file_drop {

enum class Kind { invalid, plugin, theme, server_profile, attachment };

inline Kind ParseKind(const std::string& value) {
  if (value == "plugin") return Kind::plugin;
  if (value == "theme") return Kind::theme;
  if (value == "serverProfile") return Kind::server_profile;
  if (value == "attachment") return Kind::attachment;
  return Kind::invalid;
}

template <typename Char, std::size_t N>
bool EndsWith(const Char* path, std::size_t length, const char (&suffix)[N]) {
  constexpr std::size_t suffix_length = N - 1;
  if (length < suffix_length) return false;
  const Char* tail = path + length - suffix_length;
  for (std::size_t i = 0; i < suffix_length; ++i) {
    auto value = tail[i];
    if (value >= 'A' && value <= 'Z') value += 'a' - 'A';
    if (value != suffix[i]) return false;
  }
  return true;
}

template <typename Char>
bool Accepts(Kind kind, const std::basic_string<Char>& path, bool directory,
             Char separator) {
  if (directory) return kind == Kind::plugin;
  const auto* chars = path.data();
  const auto length = path.size();
  switch (kind) {
    case Kind::plugin: {
      constexpr char manifest[] = "plugin.json";
      constexpr auto name_length = sizeof(manifest) - 1;
      return EndsWith(chars, length, ".tar.gz") || EndsWith(chars, length, ".tgz") ||
             (length > name_length && path[length - name_length - 1] == separator &&
              std::equal(manifest, manifest + name_length, chars + length - name_length));
    }
    case Kind::theme:
      return EndsWith(chars, length, ".zip") ||
             (length > 10 && path[length - 11] == separator &&
              EndsWith(chars, length, "theme.json"));
    case Kind::server_profile:
      return EndsWith(chars, length, ".json");
    case Kind::attachment:
      return EndsWith(chars, length, ".png") || EndsWith(chars, length, ".jpg") ||
             EndsWith(chars, length, ".jpeg") || EndsWith(chars, length, ".txt") ||
             EndsWith(chars, length, ".csv") || EndsWith(chars, length, ".json") ||
             EndsWith(chars, length, ".pdf") || EndsWith(chars, length, ".m4a") ||
             EndsWith(chars, length, ".mp4");
    case Kind::invalid:
      return false;
  }
  return false;
}

}  // namespace file_drop

#endif  // EKDYS_DESKTOP_FILE_DROP_TYPES_H_
