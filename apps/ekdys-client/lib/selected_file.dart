import 'dart:async';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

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
      final bytes = await const MethodChannel('app.ekdys/client')
          .invokeMethod<Uint8List>(nativeMethod, arguments);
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
