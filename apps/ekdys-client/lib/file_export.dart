import 'dart:io';
import 'dart:typed_data';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart'
    show MethodChannel, MissingPluginException;

const _channel = MethodChannel('app.ekdys/client');

/// Writes an explicit user export to the destination selected by the system.
Future<bool> saveSelectedFile(
  String name, {
  required Future<Uint8List?> Function() read,
  required bool Function() current,
  required int limit,
  required String error,
  bool createOnly = false,
}) async {
  if (!current()) return false;
  final int? token;
  try {
    token = await _channel.invokeMethod<int>(
      'chooseAttachmentDestination',
      name,
    );
  } on MissingPluginException {
    final location = await getSaveLocation(suggestedName: name);
    if (location == null) return false;
    return _writeSelectedFile(read, current, limit, error, (bytes) async {
      if (createOnly) {
        await _channel.invokeMethod<void>('writeDocumentCopy', [
          location.path,
          bytes,
        ]);
        return;
      }
      await File(location.path).writeAsBytes(bytes, flush: true);
    });
  }
  if (token == null) return false;
  try {
    return await _writeSelectedFile(
      read,
      current,
      limit,
      error,
      (bytes) => _channel.invokeMethod<void>('writeAttachment', {
        'token': token,
        'bytes': bytes,
      }),
    );
  } finally {
    await _channel.invokeMethod<void>('releaseAttachmentDestination', token);
  }
}

Future<bool> _writeSelectedFile(
  Future<Uint8List?> Function() read,
  bool Function() current,
  int limit,
  String error,
  Future<void> Function(Uint8List) write,
) async {
  if (!current()) return false;
  final bytes = await read();
  try {
    if (!current()) return false;
    if (bytes == null || bytes.isEmpty || bytes.length > limit) {
      throw FormatException(error);
    }
    await write(bytes);
    return true;
  } finally {
    bytes?.fillRange(0, bytes.length, 0);
  }
}
