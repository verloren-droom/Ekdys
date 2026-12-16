import 'dart:convert';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import 'bridge/plugin_attachments.dart';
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

const _channel = MethodChannel('app.ekdys/client');
const _imageTypes = {
  'png': ('image/png', 'public.png', LocalImageFormat.png),
  'jpg': ('image/jpeg', 'public.jpeg', LocalImageFormat.jpeg),
  'jpeg': ('image/jpeg', 'public.jpeg', LocalImageFormat.jpeg),
};
const _fileTypes = {
  'txt': ('text/plain', 'public.plain-text'),
  'csv': ('text/csv', 'public.comma-separated-values-text'),
  'json': ('application/json', 'public.json'),
  'pdf': ('application/pdf', 'com.adobe.pdf'),
  'm4a': ('audio/mp4', 'com.apple.m4a-audio'),
  'mp4': ('video/mp4', 'public.mpeg-4'),
};
String attachmentExtension(String name) =>
    name.substring(name.lastIndexOf('.') + 1).toLowerCase();
LocalImageFormat? attachmentImageFormat(String? name) => name == null
    ? LocalImageFormat.png
    : name.contains('.')
    ? _imageTypes[attachmentExtension(name)]?.$3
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
  if (!name.contains('.') || !_fileTypes.containsKey(extension)) {
    throw const FormatException('attachment_format_invalid');
  }
  if (attachmentMediaFormat(name) case final format?) {
    await openLocalMedia(content, format);
  } else if (extension == 'pdf') {
    final header = String.fromCharCodes(await content.readAt(0, 9));
    if (!RegExp(r'^%PDF-(?:1[.][0-7]|2[.]0)[\r\n]$').hasMatch(header)) {
      throw const FormatException('attachment_file_invalid');
    }
  } else if (content.bytes case final bytes?) {
    final text = attachmentText(bytes);
    if (extension == 'json') jsonDecode(text);
  } else {
    await for (final text in utf8.decoder.bind(content.blocks())) {
      _validateText(text);
    }
  }
}

Stream<Uint8List> _sourceBlocks(int source, bool Function() current) async* {
  while (current()) {
    final bytes = await _channel.invokeMethod<Uint8List>(
      'readAttachmentSource',
      [source, AttachmentContent.blockBytes],
    );
    if (bytes == null) return;
    if (bytes.isEmpty) throw const FormatException('attachment_file_invalid');
    try {
      yield bytes;
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  }
}

Future<List<LocalAttachment>> readAttachmentSources(
  List<Object> results, {
  required int? maxBytes,
  required int maxCount,
  required List<String> formats,
  required bool Function() current,
}) async {
  final files = <LocalAttachment>[];
  final tokens = <int>[
    for (final result in results)
      if (result case {'source': final int token}) token,
  ];
  try {
    try {
      if (results.length > maxCount) {
        throw const FormatException('attachment_count_exceeded');
      }
      for (final result in results) {
        if (!current()) throw const FormatException('attachment_expired');
        if (result case {'bytes': final Uint8List bytes}) {
          files.add(
            LocalAttachment.fromBytes(
              bytes,
              (result as Map)['name'] as String?,
            ),
          );
        } else if (result case {
          'name': final String name,
          'source': final int token,
        }) {
          final size = (result as Map)['size'] as int?;
          try {
            files.add(
              await _captureSelection(
                checkedAttachmentName(name),
                size,
                () => _sourceBlocks(token, current),
                maxBytes: maxBytes,
                formats: formats,
                current: current,
              ),
            );
          } on PlatformException catch (error) {
            if (error.code != 'attachment_read_failed') rethrow;
            files.add(LocalAttachment.metadata(name, size ?? 0));
          } on FormatException catch (error) {
            if (error.message != 'attachment_file_size') rethrow;
            files.add(LocalAttachment.metadata(name, size ?? 0));
          }
        } else {
          throw const FormatException('attachment_selection_invalid');
        }
      }
    } finally {
      if (tokens.isNotEmpty) {
        await _channel.invokeMethod<void>('releaseAttachmentSources', tokens);
      }
    }
    return files;
  } catch (_) {
    // Inline payloads can still be waiting behind an expired native source.
    for (final result in results.skip(files.length)) {
      if (result case {'bytes': final Uint8List bytes}) {
        bytes.fillRange(0, bytes.length, 0);
      }
    }
    await Future.wait(files.map((file) => file.clear()));
    rethrow;
  }
}

final class AttachmentClipboard {
  const AttachmentClipboard._(this._limit);
  final int _limit;

  static Future<AttachmentClipboard?> detect() async {
    try {
      final limit = await _channel.invokeMethod<Object>(
        'attachmentClipboardLimit',
      );
      if (limit is int && limit > 0) {
        return AttachmentClipboard._(limit);
      }
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
    return null;
  }

  bool canCopy(int bytes) => bytes > 0 && bytes <= _limit;

  Future<bool> copy(String? name, Uint8List bytes) async {
    if (name != null) checkedAttachmentName(name);
    if (!canCopy(bytes.length)) return false;
    return await _channel.invokeMethod<bool>('copyLocalAttachment', {
          'name': name,
          'bytes': bytes,
        }) ==
        true;
  }

  Future<List<LocalAttachment>> paste(
    PluginAttachments policy,
    bool Function() current,
  ) async {
    final result = await _channel.invokeMethod<Object>('pasteLocalAttachment');
    return readAttachmentSources(
      [?result],
      maxBytes: policy.maxBytes,
      maxCount: 1,
      formats: policy.formats,
      current: current,
    );
  }
}

bool _active() => true;

Future<LocalAttachment> readAttachmentFile(
  XFile file, {
  required int? maxBytes,
  required List<String> formats,
  bool imagesOnly = false,
  bool Function() current = _active,
}) async {
  final name = checkedAttachmentName(file.name);
  final length = await file.length();
  return _captureSelection(
    name,
    length,
    file.openRead,
    maxBytes: maxBytes,
    formats: formats,
    current: current,
    imagesOnly: imagesOnly,
  );
}

Future<LocalAttachment> _captureSelection(
  String name,
  int? length,
  Stream<Uint8List> Function() chunks, {
  required int? maxBytes,
  required List<String> formats,
  required bool Function() current,
  bool imagesOnly = false,
}) async {
  final extension = attachmentExtension(name);
  final image = _imageTypes[extension]?.$3;
  if (!name.contains('.') ||
      (image == null && (imagesOnly || !_fileTypes.containsKey(extension))) ||
      !formats.contains(image?.name ?? extension) ||
      (length != null &&
          (!validAttachmentLength(length) ||
              (maxBytes != null && length > maxBytes)))) {
    return LocalAttachment.metadata(name, length ?? 0);
  }
  final content = await AttachmentContent.capture(
    chunks(),
    length: length,
    limit: maxBytes,
    current: current,
  );
  return LocalAttachment.content(content, name);
}

Future<List<LocalAttachment>> selectAttachmentFiles({
  required int? maxBytes,
  required int maxCount,
  required List<String> formats,
  bool imagesOnly = false,
  bool Function() current = _active,
}) async {
  final supported = {
    for (final entry in _imageTypes.entries)
      if (formats.contains(entry.value.$3.name))
        entry.key: (entry.value.$1, entry.value.$2),
    if (!imagesOnly)
      for (final entry in _fileTypes.entries)
        if (formats.contains(entry.key)) entry.key: entry.value,
  };
  if (supported.isEmpty) return [];
  final mimeTypes = supported.values.map((type) => type.$1).toSet().toList();
  List<Object>? results;
  var native = true;
  try {
    results = await _channel.invokeListMethod<Object>('selectAttachmentFiles', {
      'types': mimeTypes,
      'maxCount': maxCount,
    });
  } on MissingPluginException {
    native = false;
  }
  if (native) {
    return readAttachmentSources(
      results ?? const [],
      maxBytes: maxBytes,
      maxCount: maxCount,
      formats: imagesOnly
          ? formats.where((f) => f == 'png' || f == 'jpeg').toList()
          : formats,
      current: current,
    );
  }
  final groups = [
    XTypeGroup(
      label: supported.keys.map((format) => format.toUpperCase()).join(' / '),
      extensions: supported.keys.toList(),
      mimeTypes: mimeTypes,
      uniformTypeIdentifiers: supported.values
          .map((type) => type.$2)
          .toSet()
          .toList(),
    ),
  ];
  final selected = maxCount == 1
      ? <XFile>[?await openFile(acceptedTypeGroups: groups)]
      : await openFiles(acceptedTypeGroups: groups);
  if (selected.length > maxCount) {
    throw const FormatException('attachment_count_exceeded');
  }
  final files = <LocalAttachment>[];
  try {
    for (final file in selected) {
      files.add(
        await readAttachmentFile(
          file,
          formats: formats,
          maxBytes: maxBytes,
          imagesOnly: imagesOnly,
          current: current,
        ),
      );
    }
    return files;
  } catch (_) {
    for (final file in files) {
      await file.clear();
    }
    rethrow;
  }
}
