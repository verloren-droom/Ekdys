import 'dart:convert';
import 'dart:typed_data';

const attachmentPartBytes = 1152;
const attachmentPageParts = 8;
const transferPageBytes = attachmentPartBytes * attachmentPageParts;

Uint8List decodeTransferPage(Object? value) {
  if (value is! String ||
      value.isEmpty ||
      value.length > transferPageBytes ~/ 3 * 4) {
    throw const FormatException('gui_view_invalid');
  }
  final bytes = base64Decode(value);
  if (base64Encode(bytes) != value) {
    bytes.fillRange(0, bytes.length, 0);
    throw const FormatException('gui_view_invalid');
  }
  return bytes;
}
