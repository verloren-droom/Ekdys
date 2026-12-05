import 'dart:io';
import 'dart:typed_data';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart' show MethodChannel;

import 'bridge/plugin_attachments.dart';

const _channel = MethodChannel('app.ekdys/client');

bool get supportsAttachmentExport =>
    Platform.isAndroid ||
    Platform.isMacOS ||
    Platform.isLinux ||
    Platform.isWindows;

/// Writes an explicit user export to the destination selected by the system.
Future<void> saveAttachmentAs(
  String name, {
  required Future<Uint8List?> Function() read,
  required bool Function() current,
}) async {
  checkedAttachmentName(name);
  if (!current()) return;
  if (Platform.isAndroid) {
    final token = await _channel.invokeMethod<int>(
      'chooseAttachmentDestination',
      name,
    );
    if (token == null) return;
    try {
      await _writeAttachment(
        read,
        current,
        (bytes) => _channel.invokeMethod<void>('writeAttachment', {
          'token': token,
          'bytes': bytes,
        }),
      );
    } finally {
      await _channel.invokeMethod<void>('releaseAttachmentDestination', token);
    }
    return;
  }
  final location = await getSaveLocation(suggestedName: name);
  if (location != null) {
    await _writeAttachment(read, current, (bytes) async {
      await File(location.path).writeAsBytes(bytes, flush: true);
    });
  }
}

Future<void> _writeAttachment(
  Future<Uint8List?> Function() read,
  bool Function() current,
  Future<void> Function(Uint8List) write,
) async {
  if (!current()) return;
  final bytes = await read();
  try {
    if (!current()) return;
    if (bytes == null ||
        bytes.isEmpty ||
        bytes.length > maxPluginAttachmentBytes) {
      throw const FormatException('attachment_file_size');
    }
    await write(bytes);
  } finally {
    bytes?.fillRange(0, bytes.length, 0);
  }
}
