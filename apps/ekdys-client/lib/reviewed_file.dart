import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

const _platform = MethodChannel('app.ekdys/client');

enum ReviewAccess {
  inPlace,
  local,
  copy;

  static Future<ReviewAccess?> detect() async {
    final mode = await _platform.invokeMethod<String>('reviewedDocumentMode');
    return values.where((value) => value.name == mode).firstOrNull;
  }

  Future<ReviewedFile?> choose(bool Function() current) async {
    if (this == local) {
      final file = await openFile();
      if (file == null || !current()) return null;
      final response = await _platform.invokeListMethod<Object?>(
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
    final response = await _platform.invokeMapMethod<String, Object?>(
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
    _platform.invokeMethod<void>('releaseReviewedDocument', token);

/// Only the trusted host retains the picker result. The snapshot is consumed
/// once, independently of the longer-lived revision used for edits.
final class ReviewedFile {
  ReviewedFile._(
    this.name,
    this._bytes, {
    String? path,
    String? token,
    String? revision,
  }) : _path = path,
       _token = token,
       _revision = revision;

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
    final updated = await _platform.invokeMethod<String>(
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
