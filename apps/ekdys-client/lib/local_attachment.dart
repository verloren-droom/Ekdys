import 'dart:convert';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import 'bridge/plugin_attachments.dart';
import 'local_media.dart';
import 'selected_file.dart';
import 'local_image.dart' show LocalImageFormat, maxLocalImageBytes;

final class LocalAttachment {
  LocalAttachment.metadata(this.name, this.size);

  LocalAttachment.fromBytes(Uint8List data, this.name)
    : _bytes = data,
      size = data.length;

  final String? name;
  final int size;
  Uint8List? _bytes;
  Uint8List? get bytes => _bytes;

  Uint8List? takeBytes() {
    final bytes = _bytes;
    _bytes = null;
    return bytes;
  }

  void clear() => takeBytes()?.fillRange(0, size, 0);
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

String? fileAttachmentPreview(String name, Uint8List bytes) {
  checkedAttachmentName(name);
  final extension = attachmentExtension(name);
  if (!name.contains('.') || !_fileTypes.containsKey(extension)) {
    throw const FormatException('attachment_format_invalid');
  }
  if (attachmentMediaFormat(name) case final format?) {
    validateLocalMedia(bytes, format);
    return null;
  }
  if (extension == 'pdf') {
    final header = String.fromCharCodes(bytes.take(9));
    if (!RegExp(r'^%PDF-(?:1[.][0-7]|2[.]0)[\r\n]$').hasMatch(header)) {
      throw const FormatException('attachment_file_invalid');
    }
    return null;
  }
  if (bytes.length > smallPluginAttachmentBytes) {
    throw const FormatException('attachment_file_size');
  }
  final text = utf8.decode(bytes);
  if (RegExp(r'[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]').hasMatch(text)) {
    throw const FormatException('attachment_file_invalid');
  }
  if (extension == 'json') jsonDecode(text);
  return text;
}

LocalAttachment? _decodeSelection(Object? value) {
  if (value == null) return null;
  if (value case {'name': final String name, 'size': final int size}
      when (value as Map).length == 2 && size >= 0) {
    return LocalAttachment.metadata(name, size);
  }
  if (value case {'bytes': final Uint8List bytes, 'name': final String name}
      when (value as Map).length == 2) {
    return LocalAttachment.fromBytes(bytes, name);
  }
  if (value case {'bytes': final Uint8List bytes}
      when (value as Map).length == 1) {
    return LocalAttachment.fromBytes(bytes, null);
  }
  throw const FormatException('attachment_selection_invalid');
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
        return AttachmentClipboard._(limit.clamp(1, maxPluginAttachmentBytes));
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

  Future<LocalAttachment?> paste() async => _decodeSelection(
    await _channel.invokeMethod<Object>('pasteLocalAttachment'),
  );
}

Future<LocalAttachment> readAttachmentFile(
  XFile file, {
  required int maxBytes,
  required List<String> formats,
  bool imagesOnly = false,
}) async {
  final name = checkedAttachmentName(file.name);
  final extension = attachmentExtension(name);
  final image = _imageTypes[extension]?.$3;
  if (!name.contains('.') ||
      (image == null && (imagesOnly || !_fileTypes.containsKey(extension))) ||
      !formats.contains(image?.name ?? extension)) {
    return LocalAttachment.metadata(name, await file.length());
  }
  try {
    final bytes = await readSelectedFile(
      file,
      limit: image != null && maxBytes > maxLocalImageBytes
          ? maxLocalImageBytes
          : maxBytes,
      error: 'attachment_file_size',
    );
    return LocalAttachment.fromBytes(bytes, name);
  } on FormatException {
    return LocalAttachment.metadata(name, await file.length());
  }
}

Future<List<LocalAttachment>> selectAttachmentFiles({
  required int maxBytes,
  required int maxCount,
  required List<String> formats,
  bool imagesOnly = false,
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
  try {
    final results = await _channel.invokeListMethod<Object>(
      'selectAttachmentFiles',
      {'types': mimeTypes, 'maxCount': maxCount, 'maxBytes': maxBytes},
    );
    if (results == null) return [];
    final files = <LocalAttachment>[];
    try {
      if (results.length > maxCount) {
        throw const FormatException('attachment_count_exceeded');
      }
      for (final result in results) {
        final file = _decodeSelection(result);
        if (file == null) {
          throw const FormatException('attachment_selection_invalid');
        }
        files.add(file);
      }
      return files;
    } catch (_) {
      for (final value in results) {
        if (value case {'bytes': final Uint8List bytes}) {
          bytes.fillRange(0, bytes.length, 0);
        }
      }
      rethrow;
    }
  } on MissingPluginException {
    // The registered file_selector reads the selected files below.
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
        ),
      );
    }
    return files;
  } catch (_) {
    for (final file in files) {
      file.clear();
    }
    rethrow;
  }
}
