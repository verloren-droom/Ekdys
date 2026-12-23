import 'dart:io';
import 'dart:typed_data';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart'
    show MissingPluginException, PlatformException;

import '../attachment_content.dart';
import 'host_channel.dart';

/// The producer transfers its buffer only after the user chooses a destination.
Future<bool> saveSelectedFile(
  String name, {
  required Future<Uint8List?> Function() read,
  required bool Function() current,
  required int limit,
  required String error,
  bool createOnly = false,
}) => saveSelectedContent(
  name,
  current: current,
  read: () async {
    final bytes = await read();
    if (bytes == null || bytes.isEmpty || bytes.length > limit) {
      bytes?.fillRange(0, bytes.length, 0);
      if (!current()) return null;
      throw FormatException(error);
    }
    return AttachmentContent.memory(bytes);
  },
  createOnly: createOnly,
);

/// Each export owns one source handle and, on mobile, one destination grant.
Future<bool> saveSelectedContent(
  String name, {
  required Future<AttachmentContent?> Function() read,
  required bool Function() current,
  bool createOnly = false,
}) async {
  if (!current()) return false;
  final int? token;
  try {
    token = await clientChannel.invokeMethod<int>(
      'chooseAttachmentDestination',
      name,
    );
  } on MissingPluginException {
    if (!current()) return false;
    final location = await getSaveLocation(suggestedName: name);
    if (location == null || !current()) return false;
    return _withContent(read, current, (content) async {
      if (createOnly) {
        // The desktop document adapter provides exclusive creation.
        await content.withBytes(
          (bytes) => clientChannel.invokeMethod<void>('writeDocumentCopy', [
            location.path,
            bytes,
          ]),
        );
        return true;
      }
      return writeSelectedBlocks(
        File(location.path),
        content.blocks(),
        current,
      );
    });
  }
  if (token == null) return false;
  bool? completed;
  try {
    completed = await _withContent(read, current, (content) async {
      var written = 0;
      await for (final block in content.blocks()) {
        if (!current()) return false;
        written += block.length;
        await clientChannel.invokeMethod<void>('writeAttachment', {
          'token': token,
          'bytes': block,
          if (written < content.size) 'more': true,
        });
        if (written < content.size && !current()) return false;
      }
      return written == content.size;
    });
    return completed;
  } finally {
    // The final acknowledged block has already closed the native grant.
    // An interrupted operation still needs to abandon its partial output.
    if (completed != true) {
      try {
        await clientChannel.invokeMethod<void>(
          'releaseAttachmentDestination',
          token,
        );
      } on MissingPluginException {
        // The engine has already detached its native adapters.
      } on PlatformException {
        // A failed write already has a diagnostic. A normal cancellation
        // must not hide a failure to release the grant.
        if (completed == false) rethrow;
      }
    }
  }
}

Future<bool> _withContent(
  Future<AttachmentContent?> Function() read,
  bool Function() current,
  Future<bool> Function(AttachmentContent) write,
) async {
  if (!current()) return false;
  final content = await read();
  try {
    if (!current()) return false;
    if (content == null || content.size == 0) {
      throw const FormatException('attachment_unavailable');
    }
    return await write(content);
  } finally {
    await content?.close();
  }
}

Future<bool> writeSelectedBlocks(
  File destination,
  Stream<Uint8List> blocks,
  bool Function() current,
) => stageSelectedFile(destination, current, (file) async {
  final output = await file.open(mode: FileMode.writeOnly);
  try {
    await for (final block in blocks) {
      if (!current()) return false;
      await output.writeFrom(block);
      if (!current()) return false;
    }
    await output.flush();
    return true;
  } finally {
    await output.close();
  }
});

/// The writer must flush and close the staged file before returning.
/// Only a complete export can replace a previous file at the confirmed path.
Future<bool> stageSelectedFile(
  File destination,
  bool Function() current,
  Future<bool> Function(File) write,
) async {
  if (!current()) return false;
  final staging = await destination.parent.createTemp('.ekdys-export-');
  var published = false;
  try {
    if (!current()) return false;
    final file = File.fromUri(staging.uri.resolve('content'));
    if (!await write(file) || !current()) return false;
    await file.rename(destination.path);
    published = true;
    return true;
  } finally {
    try {
      await staging.delete(recursive: !published);
    } on PathNotFoundException {
      // Nothing remains to release.
    } on FileSystemException {
      // After rename, an empty staging directory cannot undo the export.
      if (!published) rethrow;
    }
  }
}
