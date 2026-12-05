import 'dart:convert';

/// Bound nesting before decoding and reject ambiguous keys at every object.
Map<String, dynamic> decodeBoundedObject(
  String source, {
  required int maxBytes,
  int maxDepth = 8,
}) {
  if (source.length > maxBytes || utf8.encode(source).length > maxBytes) {
    throw const FormatException('json_size');
  }
  final scopes = <Set<String>?>[];
  for (var i = 0; i < source.length; i++) {
    final code = source.codeUnitAt(i);
    if (code == 34) {
      final start = i++;
      for (; i < source.length; i++) {
        final current = source.codeUnitAt(i);
        if (current == 92) {
          i++;
        } else if (current == 34) {
          break;
        }
      }
      if (i >= source.length) throw const FormatException('json_string');
      final text = jsonDecode(source.substring(start, i + 1)) as String;
      for (var n = 0; n < text.length; n++) {
        final unit = text.codeUnitAt(n);
        if (unit >= 0xd800 && unit <= 0xdbff) {
          if (++n >= text.length ||
              text.codeUnitAt(n) < 0xdc00 ||
              text.codeUnitAt(n) > 0xdfff) {
            throw const FormatException('json_unicode');
          }
        } else if (unit >= 0xdc00 && unit <= 0xdfff) {
          throw const FormatException('json_unicode');
        }
      }
      var next = i + 1;
      while (next < source.length && ' \t\r\n'.contains(source[next])) {
        next++;
      }
      if (next < source.length && source[next] == ':') {
        if (scopes.isEmpty || scopes.last == null || !scopes.last!.add(text)) {
          throw const FormatException('json_duplicate_key');
        }
      }
    } else if (code == 123 || code == 91) {
      scopes.add(code == 123 ? <String>{} : null);
      if (scopes.length > maxDepth) throw const FormatException('json_depth');
    } else if (code == 125 || code == 93) {
      if (scopes.isEmpty || (scopes.last == null) != (code == 93)) {
        throw const FormatException('json_structure');
      }
      scopes.removeLast();
    }
  }
  final value = jsonDecode(source);
  if (value is! Map<String, dynamic>) {
    throw const FormatException('json_object');
  }
  return value;
}

bool exactFields(Map<String, dynamic> value, Set<String> fields) =>
    value.length == fields.length && value.keys.every(fields.contains);

String boundedText(Object? value, int bytes, {bool preformatted = false}) {
  if (value is! String ||
      utf8.encode(value).length > bytes ||
      value.runes.any(
        (c) =>
            (c < 32 && !(preformatted && (c == 10 || c == 9))) ||
            (c >= 127 && c <= 159) ||
            (c >= 0xd800 && c <= 0xdfff),
      )) {
    throw const FormatException('gui_text_invalid');
  }
  return value;
}
