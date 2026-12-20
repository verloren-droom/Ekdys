import 'dart:io';
import 'dart:typed_data';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart' show MissingPluginException;

import 'host_channel.dart';

/// Writes an explicit user export to the destination selected by the system.
Future<bool> saveSelectedFile(
  String name, {
  required Future<Uint8List?> Function() read,
  required bool Function() current,
  required int limit,
  required String error,
  bool createOnly = false,
}) async {
  return withExportDestination(name, current, (path, token) async {
    return _writeSelectedFile(read, current, limit, error, (bytes) async {
      if (token != null) {
        await writeExportBlock(token, bytes, last: true);
      } else if (createOnly) {
        await clientChannel.invokeMethod<void>('writeDocumentCopy', [
          path!,
          bytes,
        ]);
      } else {
        return writeSelectedBlocks(File(path!), Stream.value(bytes), current);
      }
      return true;
    });
  });
}

Future<bool> withExportDestination(
  String name,
  bool Function() current,
  Future<bool> Function(String? path, int? token) export,
) async {
  if (!current()) return false;
  final int? token;
  try {
    token = await clientChannel.invokeMethod<int>(
      'chooseAttachmentDestination',
      name,
    );
  } on MissingPluginException {
    final location = await getSaveLocation(suggestedName: name);
    if (location == null || !current()) return false;
    return export(location.path, null);
  }
  if (token == null) return false;
  try {
    if (!current()) return false;
    return await export(null, token);
  } finally {
    await clientChannel.invokeMethod<void>(
      'releaseAttachmentDestination',
      token,
    );
  }
}

Future<void> writeExportBlock(
  int token,
  Uint8List bytes, {
  required bool last,
}) => clientChannel.invokeMethod<void>('writeAttachment', {
  'token': token,
  'bytes': bytes,
  if (!last) 'more': true,
});

/// Stage in the selected destination's filesystem. Only a complete, flushed
/// export can replace a previous file at the user-confirmed path.
Future<bool> writeSelectedBlocks(
  File destination,
  Stream<Uint8List> blocks,
  bool Function() current,
) async {
  if (!current()) return false;
  final staging = await destination.parent.createTemp('.ekdys-export-');
  try {
    final file = File('${staging.path}/content');
    final output = await file.open(mode: FileMode.writeOnly);
    try {
      await for (final block in blocks) {
        if (!current()) return false;
        await output.writeFrom(block);
      }
      await output.flush();
    } finally {
      await output.close();
    }
    if (!current()) return false;
    await file.rename(destination.path);
    return true;
  } finally {
    await staging.delete(recursive: true);
  }
}

Future<bool> _writeSelectedFile(
  Future<Uint8List?> Function() read,
  bool Function() current,
  int limit,
  String error,
  Future<bool> Function(Uint8List) write,
) async {
  if (!current()) return false;
  final bytes = await read();
  try {
    if (!current()) return false;
    if (bytes == null || bytes.isEmpty || bytes.length > limit) {
      throw FormatException(error);
    }
    return await write(bytes);
  } finally {
    bytes?.fillRange(0, bytes.length, 0);
  }
}
