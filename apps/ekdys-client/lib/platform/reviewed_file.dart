import 'dart:async';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import 'file_export.dart';
import 'host_channel.dart';
import 'selected_file.dart';

enum ReviewFailure implements Exception {
  changed,
  exists,
  unknown,
  unavailable;

  bool get requiresReselection => this == unknown || this == changed;
}

Future<T> _access<T>(
  Future<T> Function() operation, {
  bool writing = false,
}) async {
  try {
    return await operation();
  } on PlatformException catch (failure) {
    throw switch (failure.code) {
      'document_changed' => ReviewFailure.changed,
      'document_exists' => ReviewFailure.exists,
      'document_unknown' => ReviewFailure.unknown,
      'document_unavailable' => ReviewFailure.unavailable,
      _ => writing ? ReviewFailure.unknown : ReviewFailure.unavailable,
    };
  } on MissingPluginException {
    throw writing ? ReviewFailure.unknown : ReviewFailure.unavailable;
  }
}

enum ReviewAccess {
  inPlace,
  local,
  copy;

  static Future<ReviewAccess?> detect() async {
    final mode = await clientChannel.probe<String>('reviewedDocumentMode');
    return values.where((value) => value.name == mode).firstOrNull;
  }

  Future<ReviewedFile?> choose(bool Function() current) async {
    if (!current()) return null;
    final file = await _access(() => _choose(current));
    if (current()) return file;
    await file?.close();
    return null;
  }

  Future<ReviewedFile?> _choose(bool Function() current) async {
    if (this == local) {
      final file = await openFile();
      if (file == null || !current()) return null;
      final response = await clientChannel.invokeMethod<Object>(
        'openReviewedDocument',
        [file.path],
      );
      if (response case [final String revision, final Uint8List data]) {
        return ReviewedFile._(
          file.name,
          data,
          path: revision.isEmpty ? null : file.path,
          revision: revision.isEmpty ? null : revision,
        );
      }
      clearSelectedBytes(response);
      throw ReviewFailure.unavailable;
    }
    final response = await clientChannel.invokeMethod<Object>(
      'chooseReviewedDocument',
    );
    if (response == null) return null;
    if (response is! Map) {
      clearSelectedBytes(response);
      throw ReviewFailure.unavailable;
    }
    final token = response['token'];
    final data = response['data'];
    final revision = response['revision'];
    final name = response['name'] ?? 'document.txt';
    final valid = this == copy
        ? token == null && revision == null
        : token is String &&
              token.isNotEmpty &&
              revision is String &&
              revision.isNotEmpty;
    if (!valid ||
        !response.keys.every(
          const {'name', 'data', 'token', 'revision'}.contains,
        ) ||
        name is! String ||
        name.isEmpty ||
        data is! Uint8List) {
      clearSelectedBytes(response);
      if (token is String && token.isNotEmpty) await _release(token);
      throw ReviewFailure.unavailable;
    }
    return ReviewedFile._(
      name,
      data,
      token: token as String?,
      revision: revision as String?,
    );
  }
}

Future<void> _release(String token) =>
    clientChannel.invokeMethod<void>('releaseReviewedDocument', token);

/// Only the trusted host retains the picker result. The snapshot is consumed
/// once, independently of the longer-lived revision used for edits.
final class ReviewedFile {
  ReviewedFile._(
    this.name,
    this._bytes, {
    this._path,
    this._token,
    this._revision,
  }) : savesCopy = _revision == null;

  final String name;
  final bool savesCopy;
  Uint8List? _bytes;
  String? _token, _path, _revision;
  Completer<void>? _saving;
  Future<void>? _closing;

  T consume<T>(T Function(Uint8List) read) {
    final bytes = _bytes!;
    _bytes = null;
    try {
      return read(bytes);
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  }

  Future<void> save(Uint8List bytes) async {
    final revision = _revision;
    if (revision == null || _saving != null) {
      throw StateError('document_unavailable');
    }
    final saving = _saving = Completer<void>();
    try {
      final updated = await _access(
        () => clientChannel.invokeMethod<Object>(
          'saveReviewedDocument',
          _path != null
              ? [_path, revision, bytes]
              : {'token': _token, 'revision': revision, 'data': bytes},
        ),
        writing: true,
      );
      if (updated is! String || updated.isEmpty) {
        clearSelectedBytes(updated);
        throw ReviewFailure.unknown;
      }
      if (_closing == null) _revision = updated;
    } on ReviewFailure catch (failure) {
      if (failure.requiresReselection) _revision = null;
      rethrow;
    } finally {
      _saving = null;
      saving.complete();
    }
  }

  Future<bool> saveCopy(
    String suggested,
    int limit,
    Uint8List Function() read,
  ) {
    if (!savesCopy) throw StateError('document_unavailable');
    return _access(
      () => saveSelectedFile(
        suggested,
        createOnly: true,
        read: () async => read(),
        current: () => _closing == null,
        limit: limit,
        error: 'document_format',
      ),
    );
  }

  Future<void> close() => _closing ??= _close();

  Future<void> _close() async {
    final token = _token;
    _token = _path = _revision = null;
    clearSelectedBytes(_bytes);
    _bytes = null;
    // Retire the token now. An already dispatched write owns its native reference.
    await Future.wait([
      if (token != null) _access(() => _release(token)),
      if (_saving case final saving?) saving.future,
    ]);
  }
}
