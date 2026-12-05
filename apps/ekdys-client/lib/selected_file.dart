import 'dart:typed_data';

import 'package:file_selector/file_selector.dart';

Future<Uint8List> readSelectedFile(
  XFile file, {
  required int limit,
  required String error,
}) async {
  final length = await file.length();
  if (length < 1 || length > limit) throw FormatException(error);
  final bytes = Uint8List(length);
  var offset = 0;
  await for (final chunk in file.openRead().timeout(
    const Duration(seconds: 10),
  )) {
    if (chunk.length > length - offset) throw FormatException(error);
    bytes.setRange(offset, offset + chunk.length, chunk);
    offset += chunk.length;
  }
  if (offset != length) throw FormatException(error);
  return bytes;
}
