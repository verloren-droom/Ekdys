import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import '../attachment_content.dart';
import '../attachment_metadata.dart';
import '../local_attachment.dart';
import '../local_image.dart' show LocalImageFormat;
import 'host_channel.dart';
import 'selected_file.dart';

const _imageTypes = {
  LocalImageFormat.png: ('image/png', 'public.png'),
  LocalImageFormat.jpeg: ('image/jpeg', 'public.jpeg'),
};
const _fileTypes = {
  'txt': ('text/plain', 'public.plain-text'),
  'csv': ('text/csv', 'public.comma-separated-values-text'),
  'json': ('application/json', 'public.json'),
  'pdf': ('application/pdf', 'com.adobe.pdf'),
  'm4a': ('audio/mp4', 'com.apple.m4a-audio'),
  'mp4': ('video/mp4', 'public.mpeg-4'),
};

Stream<Uint8List> _sourceBlocks(int source, bool Function() current) async* {
  while (current()) {
    final bytes = await clientChannel.invokeMethod<Object>(
      'readAttachmentSource',
      [source, AttachmentContent.blockBytes],
    );
    if (bytes == null) return;
    if (bytes is! Uint8List) {
      clearSelectedBytes(bytes);
      throw const FormatException('attachment_file_invalid');
    }
    try {
      if (!current()) return;
      if (bytes.isEmpty || bytes.length > AttachmentContent.blockBytes) {
        throw const FormatException('attachment_file_invalid');
      }
      yield bytes;
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  }
}

Future<List<LocalAttachment>> readAttachmentSources(
  List<Object?> results, {
  required int? maxBytes,
  required int maxCount,
  required List<String> formats,
  required bool Function() current,
}) => fileSelection(() async {
  final files = <LocalAttachment>[];
  final tokens = <int>{};
  var invalid = false;
  // Collect every grant, even after a malformed item. Reject a shared cursor
  // before opening any of the files in this selection.
  for (final result in results) {
    if (result case {'source': final int token}) {
      if (token <= 0 ||
          !tokens.add(token) ||
          !result.keys.every(const {'name', 'source', 'size'}.contains)) {
        invalid = true;
      }
    } else if (result is! Map ||
        !result.keys.every(const {'name', 'bytes'}.contains)) {
      invalid = true;
    }
  }
  try {
    try {
      if (results.length > maxCount) {
        throw const FormatException('attachment_count_exceeded');
      }
      if (invalid) throw const FormatException('attachment_selection_invalid');
      for (final result in results) {
        if (!current()) throw const FormatException('attachment_expired');
        if (result case {'bytes': final Uint8List bytes}) {
          final supplied = (result as Map)['name'];
          final name = supplied == null
              ? (LocalImageFormat.jpeg.matches(bytes) ? 'image.jpg' : null)
              : checkedAttachmentName(supplied);
          if (_accepts(name, bytes.length, formats, maxBytes)) {
            files.add(LocalAttachment.fromBytes(bytes, name));
          } else {
            files.add(LocalAttachment.metadata(name, bytes.length));
            bytes.fillRange(0, bytes.length, 0);
          }
        } else if (result case {
          'name': final String name,
          'source': final int token,
        }) {
          final size = switch ((result as Map)['size']) {
            null => null,
            final int value => value,
            _ => throw const FormatException('attachment_selection_invalid'),
          };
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
            clearSelectedBytes(error.details);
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
        await clientChannel.invokeMethod<void>(
          'releaseAttachmentSources',
          tokens.toList(),
        );
      }
    }
    if (!current()) throw const FormatException('attachment_expired');
    return files;
  } catch (_) {
    // Inline payloads can still be waiting behind an expired native source.
    for (final result in results.skip(files.length)) {
      clearSelectedBytes(result);
    }
    await Future.wait(files.map((file) => file.clear()));
    rethrow;
  }
});

final class AttachmentClipboard {
  const AttachmentClipboard._(this._limit);
  final int _limit;

  static Future<AttachmentClipboard?> detect() async {
    final limit = await clientChannel.probe<int>('attachmentClipboardLimit');
    return limit != null && limit > 0 ? AttachmentClipboard._(limit) : null;
  }

  bool canCopy(int bytes) => bytes > 0 && bytes <= _limit;

  Future<bool> copy(String? name, Uint8List bytes) async {
    if (name != null) checkedAttachmentName(name);
    if (!canCopy(bytes.length)) return false;
    final reply = await fileSelection(
      () => clientChannel.invokeMethod<Object>('copyLocalAttachment', {
        'name': name,
        'bytes': bytes,
      }),
    );
    if (reply is bool) return reply;
    clearSelectedBytes(reply);
    return false;
  }

  Future<List<LocalAttachment>> paste({
    required int? maxBytes,
    required List<String> formats,
    required bool Function() current,
  }) async {
    if (!current()) return [];
    final result = await fileSelection(
      () => clientChannel.invokeMethod<Object>('pasteLocalAttachment'),
    );
    return readAttachmentSources(
      [?result],
      maxBytes: maxBytes,
      maxCount: 1,
      formats: formats,
      current: current,
    );
  }
}

bool _active() => true;

Future<List<LocalAttachment>> readDroppedAttachment(
  DroppedFile file, {
  required int? maxBytes,
  required List<String> formats,
  required bool Function() current,
}) async {
  if (file.directory) {
    throw const FormatException('attachment_selection_invalid');
  }
  if (file.path case final path?) {
    return [
      await readAttachmentFile(
        XFile(path),
        current: current,
        maxBytes: maxBytes,
        formats: formats,
      ),
    ];
  }
  final files = file.takeFiles();
  final Object source;
  if (files case {'source': int _}) {
    source = files;
  } else if (files case {'file': final Uint8List bytes}
      when files.length == 1) {
    source = {'bytes': bytes, 'name': file.name};
  } else {
    clearSelectedBytes(files);
    throw const FormatException('attachment_selection_invalid');
  }
  return readAttachmentSources(
    [source],
    current: current,
    maxCount: 1,
    maxBytes: maxBytes,
    formats: formats,
  );
}

Future<LocalAttachment> readAttachmentFile(
  XFile file, {
  required int? maxBytes,
  required List<String> formats,
  bool imagesOnly = false,
  bool Function() current = _active,
}) async {
  if (!current()) throw const FormatException('attachment_expired');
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

bool _accepts(
  String? name,
  int? length,
  List<String> formats,
  int? maxBytes, {
  bool imagesOnly = false,
}) {
  if (length != null &&
      (!validAttachmentLength(length) ||
          (maxBytes != null && length > maxBytes))) {
    return false;
  }
  final image = attachmentImageFormat(name);
  if (image != null) return formats.contains(image.name);
  if (imagesOnly || name == null || !name.contains('.')) return false;
  final extension = attachmentExtension(name);
  return _fileTypes.containsKey(extension) && formats.contains(extension);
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
  if (!current()) throw const FormatException('attachment_expired');
  if (!_accepts(name, length, formats, maxBytes, imagesOnly: imagesOnly)) {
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
}) => fileSelection(() async {
  if (!current() || maxCount < 1) return [];
  final supported = {
    for (final MapEntry(:key, :value) in attachmentImageFormats.entries)
      if (formats.contains(value.name)) key: _imageTypes[value]!,
    if (!imagesOnly)
      for (final entry in _fileTypes.entries)
        if (formats.contains(entry.key)) entry.key: entry.value,
  };
  if (supported.isEmpty) return [];
  final mimeTypes = supported.values.map((type) => type.$1).toSet().toList();
  Object? results;
  var native = true;
  try {
    results = await clientChannel.invokeMethod<Object>(
      'selectAttachmentFiles',
      {'types': mimeTypes, 'maxCount': maxCount},
    );
  } on MissingPluginException {
    native = false;
  }
  if (native) {
    if (results == null) return [];
    if (results is! List) {
      clearSelectedBytes(results);
      if (results case {'source': final int token} when token > 0) {
        await clientChannel.invokeMethod<void>('releaseAttachmentSources', [
          token,
        ]);
      }
      throw const FormatException('attachment_selection_invalid');
    }
    return readAttachmentSources(
      results,
      maxBytes: maxBytes,
      maxCount: maxCount,
      formats: imagesOnly
          ? formats.where((f) => f == 'png' || f == 'jpeg').toList()
          : formats,
      current: current,
    );
  }
  if (!current()) return [];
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
    if (!current()) throw const FormatException('attachment_expired');
    return files;
  } catch (_) {
    await Future.wait(files.map((file) => file.clear()));
    rethrow;
  }
}, formatError: 'attachment_count_exceeded');
