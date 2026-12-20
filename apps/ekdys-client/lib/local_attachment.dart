import 'dart:convert';
import 'dart:typed_data';

import 'attachment_content.dart';
import 'local_media.dart';
import 'local_image.dart' show LocalImageFormat;

final class LocalAttachment {
  LocalAttachment.metadata(this.name, this.size);

  LocalAttachment.fromBytes(Uint8List data, String? name)
    : this.content(AttachmentContent.memory(data), name);

  LocalAttachment.content(AttachmentContent data, this.name)
    : _content = data,
      size = data.size;

  final String? name;
  final int size;
  AttachmentContent? _content;
  Uint8List? get bytes => _content?.bytes;
  AttachmentContent? get content => _content;

  AttachmentContent? takeContent() {
    final content = _content;
    _content = null;
    return content;
  }

  Future<void> clear() async => await takeContent()?.close();
}

const attachmentImageFormats = {
  'png': LocalImageFormat.png,
  'jpg': LocalImageFormat.jpeg,
  'jpeg': LocalImageFormat.jpeg,
};

String attachmentExtension(String name) =>
    name.substring(name.lastIndexOf('.') + 1).toLowerCase();
LocalImageFormat? attachmentImageFormat(String? name) => name == null
    ? LocalImageFormat.png
    : name.contains('.')
    ? attachmentImageFormats[attachmentExtension(name)]
    : null;

bool allowsImageAttachments(List<String> formats) =>
    formats.contains('png') || formats.contains('jpeg');

const textFileFormats = ['txt', 'csv', 'json'];

bool supportsFileAttachmentPreview(String name) =>
    textFileFormats.contains(attachmentExtension(name)) ||
    attachmentMediaFormat(name) != null;

String attachmentText(Uint8List bytes, {bool atStart = true}) {
  final text = utf8.decode(bytes);
  _validateText(text);
  // The decoder strips a BOM even when decoding a page in the middle.
  if (!atStart &&
      bytes.length >= 3 &&
      bytes[0] == 0xef &&
      bytes[1] == 0xbb &&
      bytes[2] == 0xbf) {
    return '\ufeff$text';
  }
  return text;
}

final _invalidText = RegExp(r'[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]');

void _validateText(String text) {
  if (_invalidText.hasMatch(text)) {
    throw const FormatException('attachment_file_invalid');
  }
}

// Only the final three bytes can start an incomplete UTF-8 scalar.
int _missingUtf8Bytes(Uint8List bytes) {
  for (var count = 1; count <= 3 && count <= bytes.length; count++) {
    final lead = bytes[bytes.length - count];
    if (lead < 0x80) return 0;
    if (lead < 0xc0) continue;
    if (lead < 0xe0) return 2 - count;
    if (lead < 0xf0) return 3 - count;
    return 4 - count;
  }
  return 0;
}

// Each page owns characters starting within its range. Read at most three
// extra bytes to complete a scalar that straddles the next page.
Future<String> attachmentTextPage(AttachmentContent source, int index) async {
  const block = AttachmentContent.blockBytes;
  final start = index * block;
  if (index == 0 && source.size <= block && source.bytes != null) {
    return attachmentText(source.bytes!);
  }
  final bytes = await source.readAt(start, block);
  try {
    var first = 0;
    if (start != 0) {
      while (first < 3 &&
          first < bytes.length &&
          (bytes[first] & 0xc0) == 0x80) {
        first++;
      }
    }
    final body = Uint8List.sublistView(bytes, first);
    final end = start + bytes.length;
    final missing = _missingUtf8Bytes(body);
    if (missing <= 0 || end == source.size) {
      return attachmentText(body, atStart: start == 0);
    }
    final next = await source.readAt(end, missing);
    try {
      final page = Uint8List(body.length + next.length)
        ..setAll(0, body)
        ..setAll(body.length, next);
      try {
        return attachmentText(page, atStart: start == 0);
      } finally {
        page.fillRange(0, page.length, 0);
      }
    } finally {
      next.fillRange(0, next.length, 0);
    }
  } finally {
    bytes.fillRange(0, bytes.length, 0);
  }
}

typedef AttachmentText = ({String first, AttachmentContent? source});

Future<AttachmentText> attachmentTextPreview(AttachmentContent source) async =>
    (
      first: await attachmentTextPage(source, 0),
      source: source.size > AttachmentContent.blockBytes ? source : null,
    );

Future<void> validateAttachmentFile(
  String name,
  AttachmentContent content,
) async {
  final extension = attachmentExtension(name);
  if (!name.contains('.')) {
    throw const FormatException('attachment_format_invalid');
  }
  if (attachmentMediaFormat(name) case final format?) {
    await openLocalMedia(content, format);
  } else if (extension == 'pdf') {
    final bytes = await content.readAt(0, 9);
    try {
      final header = String.fromCharCodes(bytes);
      if (!RegExp(r'^%PDF-(?:1[.][0-7]|2[.]0)[\r\n]$').hasMatch(header)) {
        throw const FormatException('attachment_file_invalid');
      }
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  } else if (!textFileFormats.contains(extension)) {
    throw const FormatException('attachment_format_invalid');
  } else if (content.bytes case final bytes?) {
    final text = attachmentText(bytes);
    if (extension == 'json') jsonDecode(text);
  } else {
    await for (final text in utf8.decoder.bind(content.blocks())) {
      _validateText(text);
    }
  }
}
