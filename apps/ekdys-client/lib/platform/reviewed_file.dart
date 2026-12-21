import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import 'host_channel.dart';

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
    final file = await _choose(current);
    if (current()) return file;
    await file?.close();
    return null;
  }

  Future<ReviewedFile?> _choose(bool Function() current) async {
    if (this == local) {
      final file = await openFile();
      if (file == null || !current()) return null;
      final response = await clientChannel.invokeListMethod<Object?>(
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
      throw PlatformException(code: 'document_unavailable');
    }
    final response = await clientChannel.invokeMapMethod<String, Object?>(
      'chooseReviewedDocument',
    );
    if (response == null) return null;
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
    if (!valid || name is! String || name.isEmpty || data is! Uint8List) {
      if (data is Uint8List) data.fillRange(0, data.length, 0);
      if (token is String) await _release(token);
      throw PlatformException(code: 'document_unavailable');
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
  });

  final String name;
  Uint8List? _bytes;
  String? _token, _path, _revision;

  bool get savesCopy => _revision == null;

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
    if (revision == null) throw StateError('document_unavailable');
    final updated = await clientChannel.invokeMethod<String>(
      'saveReviewedDocument',
      _path != null
          ? [_path, revision, bytes]
          : {'token': _token, 'revision': revision, 'data': bytes},
    );
    if (updated == null || updated.isEmpty) {
      throw PlatformException(code: 'document_unknown');
    }
    if (_revision != null) _revision = updated;
  }

  Future<void> close() async {
    final token = _token;
    _token = _path = _revision = null;
    final data = _bytes;
    _bytes = null;
    data?.fillRange(0, data.length, 0);
    if (token != null) await _release(token);
  }
}
