import 'dart:convert';

import 'package:flutter/widgets.dart' show StringCharacters;

bool _hiddenTitleCharacter(int code) =>
    code < 32 ||
    (code >= 127 && code <= 159) ||
    code == 0x00ad ||
    code == 0x034f ||
    code == 0x061c ||
    code == 0x115f ||
    code == 0x1160 ||
    code == 0x17b4 ||
    code == 0x17b5 ||
    code == 0x180e ||
    code == 0x2800 ||
    code == 0x3164 ||
    code == 0xffa0 ||
    code == 0x200b ||
    code == 0x200e ||
    code == 0x200f ||
    (code >= 0x2028 && code <= 0x202e) ||
    (code >= 0x2060 && code <= 0x206f) ||
    code == 0xfeff ||
    (code >= 0xfff9 && code <= 0xfffb) ||
    (code >= 0x13430 && code <= 0x13455) ||
    (code >= 0x1bca0 && code <= 0x1bca3) ||
    (code >= 0x1d173 && code <= 0x1d17a) ||
    (code >= 0xd800 && code <= 0xdfff);

final _outsidePrintableAscii = RegExp(r'[^\x20-\x7e]');

/// Reject hidden controls in names, keeping shaping joiners and emoji intact.
String displayTitle(String source, {int maxCharacters = 128}) {
  final title = source.trim();
  if (title.isNotEmpty &&
      title.length <= maxCharacters &&
      !_outsidePrintableAscii.hasMatch(source)) {
    return title;
  }
  if (title.isEmpty ||
      source.runes.any(_hiddenTitleCharacter) ||
      (title.length > maxCharacters &&
          title.characters.length > maxCharacters) ||
      !title.characters.any(_visibleCharacter)) {
    throw const FormatException('invalid_display_title');
  }
  return title;
}

bool _visibleCharacter(String character) => character.runes.any(
  (code) =>
      !_hiddenTitleCharacter(code) &&
      code != 0x200c &&
      code != 0x200d &&
      !(code >= 0x180b && code <= 0x180f) &&
      !(code >= 0xfe00 && code <= 0xfe0f) &&
      !(code >= 0xe0000 && code <= 0xe0fff) &&
      String.fromCharCode(code).trim().isNotEmpty,
);

String titleInitial(String title) =>
    title.characters.firstWhere(_visibleCharacter, orElse: () => '?');

String displayVersion(String? version) => version == null ? '—' : 'v$version';

/// Keep hidden formatting in manifest text from affecting trusted dialog labels.
String visibleManifestText(String text) {
  if (!text.runes.any(_hiddenTitleCharacter)) return text;
  return text.runes.map((code) {
    if (_hiddenTitleCharacter(code)) {
      return '\\u{${code.toRadixString(16)}}';
    }
    return String.fromCharCode(code);
  }).join();
}

const maxNicknameBytes = 128;

String foldNickname(String value) => String.fromCharCodes(
  value.characters
      .map((cluster) => cluster.runes.first)
      .where((code) => code != 32)
      .map(
        (code) => code >= 0xff01 && code <= 0xff5e
            ? code - 0xfee0
            : code == 0xf9e4
            ? 0x7406
            : code,
      ),
).toLowerCase();

/// Match the server's account profile limit and character checks.
bool validNickname(String value) {
  if (value.isEmpty) return true;
  if (value.startsWith(' ') || value.endsWith(' ')) return false;
  if (value.length > maxNicknameBytes ||
      utf8.encode(value).length > maxNicknameBytes) {
    return false;
  }
  if (!value
      .split(' ')
      .any(
        (word) => word.isNotEmpty && 'a$word'.characters.skip(1).isNotEmpty,
      )) {
    return false;
  }
  final folded = foldNickname(value);
  if (const {'管理员', '管理員', 'administrator', 'admin'}.contains(folded)) {
    return false;
  }
  return !value.runes.any(
    (code) =>
        _hiddenTitleCharacter(code) ||
        code == 0x00a0 ||
        code == 0x1680 ||
        (code >= 0x2000 && code <= 0x200d) ||
        code == 0x202f ||
        code == 0x205f ||
        code == 0x3000 ||
        (code >= 0x0600 && code <= 0x0605) ||
        code == 0x06dd ||
        code == 0x070f ||
        (code >= 0x0890 && code <= 0x0891) ||
        code == 0x08e2 ||
        (code >= 0x180b && code <= 0x180f) ||
        (code >= 0xfe00 && code <= 0xfe0f) ||
        (code >= 0xfdd0 && code <= 0xfdef) ||
        (code >= 0xfff0 && code <= 0xfff8) ||
        code == 0x110bd ||
        code == 0x110cd ||
        (code >= 0xe0000 && code <= 0xe0fff) ||
        (code & 0xffff) >= 0xfffe,
  );
}
