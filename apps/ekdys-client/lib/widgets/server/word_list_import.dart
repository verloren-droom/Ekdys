import 'dart:convert';

import '../../bounded_json.dart';
import '../../platform/selected_file.dart';

const _maxWordListBytes = 8192;

List<String> parseWordList(
  List<int> bytes, {
  required int items,
  required int wordBytes,
}) {
  if (bytes.length > _maxWordListBytes) throw const FormatException('words');
  final data = decodeBoundedObject(
    utf8.decode(bytes),
    maxBytes: _maxWordListBytes,
    maxDepth: 2,
  );
  if (data.length != 1 || data['words'] is! List) {
    throw const FormatException('words');
  }
  final entries = data['words'] as List;
  if (entries.length > items) throw const FormatException('words');
  final result = <String>{};
  for (final entry in entries) {
    if (entry is! String ||
        entry.trim().isEmpty ||
        entry != entry.trim() ||
        utf8.encode(entry).length > wordBytes ||
        RegExp(r'[\x00-\x1f\x7f]').hasMatch(entry) ||
        !result.add(entry)) {
      throw const FormatException('words');
    }
  }
  return result.toList();
}

Future<List<String>?> pickWordList({
  required int items,
  required int wordBytes,
}) async {
  final bytes = await pickJsonFile(limit: _maxWordListBytes, error: 'words');
  return bytes == null
      ? null
      : parseWordList(bytes, items: items, wordBytes: wordBytes);
}
