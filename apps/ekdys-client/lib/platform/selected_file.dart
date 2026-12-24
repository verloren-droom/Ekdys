import 'dart:async';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import '../local_image.dart' show maxLocalImageBytes;
import 'host_channel.dart';

/// Keep native paths and error details out of callers. Interrupted clipboard
/// reads must not be mistaken for an empty selection and retried as text.
enum SelectionFailure implements Exception { unavailable, cancelled, failed }

Future<T> fileSelection<T>(
  Future<T> Function() action, {
  String? formatError,
}) async {
  try {
    return await action();
  } on PlatformException catch (error) {
    clearSelectedBytes(error.details);
    if (error.code == formatError) throw FormatException(error.code);
    throw switch (error.code) {
      'document_picker_unavailable' => SelectionFailure.unavailable,
      'document_picker_cancelled' ||
      'local_attachment_cancelled' => SelectionFailure.cancelled,
      _ => SelectionFailure.failed,
    };
  } on MissingPluginException {
    throw SelectionFailure.unavailable;
  }
}

/// Native selections are flat maps of buffers and metadata. Only the owner
/// that rejects or finishes consuming the selection may clear its buffers.
void clearSelectedBytes(Object? files) {
  if (files is Uint8List) {
    files.fillRange(0, files.length, 0);
  } else if (files is Map || files is List) {
    final values = files is Map ? files.values : files as List;
    for (final bytes in values.whereType<Uint8List>()) {
      bytes.fillRange(0, bytes.length, 0);
    }
  }
}

/// A drop owns its inline payload until an adapter takes it. Returning from the
/// callback releases whatever was not claimed, including a rejected delivery.
final class DroppedFile {
  DroppedFile.path(String this.path, {this.directory = false}) : name = null;
  DroppedFile.files(this._files, {this.name}) : path = null, directory = false;
  DroppedFile.bytes(Uint8List bytes, {String? name})
    : this.files({'file': bytes}, name: name);

  final String? path;
  final bool directory;
  final String? name;
  Object? _files;

  Object? takeFiles() {
    final files = _files;
    _files = null;
    return files;
  }

  Uint8List takeBytes() {
    final files = takeFiles();
    if (files case {'file': final Uint8List bytes} when files.length == 1) {
      return bytes;
    }
    clearSelectedBytes(files);
    throw const FormatException('file_drop_invalid');
  }

  void clear() => clearSelectedBytes(takeFiles());
}

Future<Uint8List?> selectAccountAvatar({required bool Function() current}) =>
    selectLocalImage(allowAnimation: true, current: current);

Future<Uint8List?> selectLocalImage({
  bool allowAnimation = false,
  required bool Function() current,
}) => pickSelectedFile(
  current: current,
  limit: maxLocalImageBytes,
  error: 'local_image_size',
  nativeMethod: 'selectLocalImage',
  formatError: 'local_image_invalid',
  arguments: allowAnimation,
  type: XTypeGroup(
    label: allowAnimation ? 'PNG / JPEG / GIF' : 'PNG / JPEG',
    extensions: ['png', 'jpg', 'jpeg', if (allowAnimation) 'gif'],
    mimeTypes: ['image/png', 'image/jpeg', if (allowAnimation) 'image/gif'],
    uniformTypeIdentifiers: [
      'public.png',
      'public.jpeg',
      if (allowAnimation) 'com.compuserve.gif',
    ],
  ),
);

const _json = XTypeGroup(
  label: 'JSON',
  extensions: ['json'],
  mimeTypes: ['application/json'],
  uniformTypeIdentifiers: ['public.json'],
);

Future<Uint8List?> pickServerProfileFile({
  required int limit,
  required bool Function() current,
}) => pickSelectedFile(
  current: current,
  limit: limit,
  error: 'server_profile_size',
  type: _json,
  nativeMethod: 'selectServerProfile',
  formatError: 'server_profile_invalid',
);

Future<Uint8List?> readDroppedProfile(
  DroppedFile file, {
  required int limit,
  required bool Function() current,
}) async {
  if (!current()) return null;
  if (file.directory) {
    throw const FormatException('server_profile_drop_invalid');
  }
  if (file.path case final path?) {
    return readSelectedPath(
      path,
      limit: limit,
      error: 'server_profile_size',
      current: current,
    );
  }
  return _checkedBytes(file.takeBytes(), limit, 'server_profile_size');
}

Uint8List _checkedBytes(Uint8List bytes, int limit, String error) {
  if (bytes.isEmpty || bytes.length > limit) {
    clearSelectedBytes(bytes);
    throw FormatException(error);
  }
  return bytes;
}

Future<Uint8List?> pickJsonFile({
  required int limit,
  required String error,
  required bool Function() current,
}) =>
    pickSelectedFile(limit: limit, error: error, type: _json, current: current);

/// A native picker can consume a document grant while it is valid. A null
/// reply is a completed cancellation. Only an absent method uses file_selector.
Future<Uint8List?> pickSelectedFile({
  required int limit,
  required String error,
  required XTypeGroup type,
  String? nativeMethod,
  String? formatError,
  Object? arguments,
  required bool Function() current,
}) => fileSelection(() async {
  if (!current()) return null;
  if (nativeMethod != null) {
    try {
      final bytes = await clientChannel.invokeMethod<Object>(
        nativeMethod,
        arguments,
      );
      if (!current()) {
        clearSelectedBytes(bytes);
        return null;
      }
      if (bytes == null) return null;
      if (bytes is! Uint8List) {
        clearSelectedBytes(bytes);
        throw SelectionFailure.failed;
      }
      return _checkedBytes(bytes, limit, error);
    } on MissingPluginException {
      if (!current()) return null;
    }
  }
  final file = await openFile(acceptedTypeGroups: [type]);
  if (file == null) return null;
  return readSelectedFile(file, limit: limit, error: error, current: current);
}, formatError: formatError);

Future<Uint8List?> readSelectedPath(
  String path, {
  required int limit,
  required String error,
  required bool Function() current,
}) =>
    readSelectedFile(XFile(path), limit: limit, error: error, current: current);

Future<({String name, Uint8List bytes})?> pickDocument({
  required int limit,
  required String error,
  required bool Function() current,
}) async {
  if (!current()) return null;
  final file = await fileSelection(() => openFile());
  if (file == null || !current()) return null;
  final bytes = await readSelectedFile(
    file,
    limit: limit,
    error: error,
    current: current,
  );
  return bytes == null ? null : (name: file.name, bytes: bytes);
}

Future<Uint8List?> readSelectedFile(
  XFile file, {
  required int limit,
  required String error,
  bool Function()? current,
}) async {
  if (current?.call() == false) return null;
  const budget = Duration(seconds: 10);
  final elapsed = Stopwatch()..start();
  Duration remaining() {
    final left = budget - elapsed.elapsed;
    if (left <= Duration.zero) throw TimeoutException(error);
    return left;
  }

  final length = await file.length().timeout(remaining());
  if (current?.call() == false) return null;
  if (length < 1 || length > limit) throw FormatException(error);
  final bytes = Uint8List(length);
  final stream = StreamIterator(file.openRead());
  var offset = 0;
  var delivered = false;
  try {
    try {
      while (await stream.moveNext().timeout(remaining())) {
        if (current?.call() == false) return null;
        final chunk = stream.current;
        if (chunk.length > length - offset) throw FormatException(error);
        bytes.setRange(offset, offset + chunk.length, chunk);
        offset += chunk.length;
      }
      if (current?.call() == false) return null;
      if (offset != length) throw FormatException(error);
    } finally {
      await stream.cancel();
    }
    if (current?.call() == false) return null;
    delivered = true;
    return bytes;
  } finally {
    if (!delivered) bytes.fillRange(0, offset, 0);
  }
}
