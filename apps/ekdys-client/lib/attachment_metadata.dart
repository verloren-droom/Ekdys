import 'bounded_json.dart';
import 'display_text.dart';

const maxExactInteger = 9007199254740991;

bool validAttachmentLength(Object? bytes) =>
    bytes is int && bytes > 0 && bytes <= maxExactInteger;

String checkedAttachmentName(Object? value) {
  final name = boundedText(value, 64);
  if (name.startsWith('.') ||
      name.trim() != name ||
      RegExp(r'[\\/:*?"<>|]').hasMatch(name)) {
    throw const FormatException('gui_items_invalid');
  }
  return displayTitle(name);
}
