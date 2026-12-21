import 'dart:async';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import '../local_image.dart' show maxLocalImageBytes;
import 'host_channel.dart';

/// Native selections are flat maps of buffers and metadata. Only the owner
/// that rejects or finishes consuming the selection may clear its buffers.
void clearSelectedBytes(Object? files) {
  if (files is Uint8List) {
    files.fillRange(0, files.length, 0);
  } else if (files is Map) {
    for (final bytes in files.values.whereType<Uint8List>()) {
      bytes.fillRange(0, bytes.length, 0);
    }
  }
}

Future<Uint8List?> selectAccountAvatar() =>
    selectLocalImage(allowAnimation: true);

Future<Uint8List?> selectLocalImage({bool allowAnimation = false}) =>
    pickSelectedFile(
      limit: maxLocalImageBytes,
      error: 'local_image_size',
      nativeMethod: 'selectLocalImage',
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

Future<Uint8List?> pickServerProfileFile({required int limit}) =>
    pickSelectedFile(
      limit: limit,
      error: 'server_profile_size',
      type: _json,
      nativeMethod: 'selectServerProfile',
    );

Future<Uint8List?> pickJsonFile({required int limit, required String error}) =>
    pickSelectedFile(limit: limit, error: error, type: _json);

/// A native picker can consume a document grant while it is valid. A null
/// reply is a completed cancellation. Only an absent method uses file_selector.
Future<Uint8List?> pickSelectedFile({
  required int limit,
  required String error,
  required XTypeGroup type,
  String? nativeMethod,
  Object? arguments,
}) async {
  if (nativeMethod != null) {
    try {
      final bytes = await clientChannel.invokeMethod<Uint8List>(
        nativeMethod,
        arguments,
      );
      if (bytes != null && (bytes.isEmpty || bytes.length > limit)) {
        bytes.fillRange(0, bytes.length, 0);
        throw FormatException(error);
      }
      return bytes;
    } on MissingPluginException {
      // This runner delegates the selection to file_selector.
    }
  }
  final file = await openFile(acceptedTypeGroups: [type]);
  if (file == null) return null;
  return readSelectedFile(file, limit: limit, error: error);
}

Future<Uint8List> readSelectedPath(
  String path, {
  required int limit,
  required String error,
}) => readSelectedFile(XFile(path), limit: limit, error: error);

Future<({String name, Uint8List bytes})?> pickDocument({
  required int limit,
  required String error,
  required bool Function() current,
}) async {
  final file = await openFile();
  if (file == null || !current()) return null;
  final bytes = await readSelectedFile(file, limit: limit, error: error);
  if (!current()) {
    bytes.fillRange(0, bytes.length, 0);
    return null;
  }
  return (name: file.name, bytes: bytes);
}

Future<Uint8List> readSelectedFile(
  XFile file, {
  required int limit,
  required String error,
}) async {
  const budget = Duration(seconds: 10);
  final elapsed = Stopwatch()..start();
  Duration remaining() {
    final left = budget - elapsed.elapsed;
    if (left <= Duration.zero) throw TimeoutException(error);
    return left;
  }

  final length = await file.length().timeout(remaining());
  if (length < 1 || length > limit) throw FormatException(error);
  final bytes = Uint8List(length);
  final stream = StreamIterator(file.openRead());
  var offset = 0;
  try {
    try {
      while (await stream.moveNext().timeout(remaining())) {
        final chunk = stream.current;
        if (chunk.length > length - offset) throw FormatException(error);
        bytes.setRange(offset, offset + chunk.length, chunk);
        offset += chunk.length;
      }
      if (offset != length) throw FormatException(error);
    } finally {
      await stream.cancel();
    }
    return bytes;
  } catch (_) {
    bytes.fillRange(0, offset, 0);
    rethrow;
  }
}
