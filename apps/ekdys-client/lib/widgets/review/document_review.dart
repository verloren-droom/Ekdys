import 'dart:convert';
import 'dart:async';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter/services.dart';

import '../../display_text.dart';
import '../../file_export.dart';
import '../../selected_file.dart';
import 'text_patch.dart';

enum _SaveMode { inPlace, copy }

/// Owned by the host workspace. The plugin cannot invoke these methods or see the file.
class DocumentReview extends ChangeNotifier {
  DocumentReview(this.source, this.patch) {
    unawaited(_checkEditing());
  }
  final String source;
  final TextPatch patch;
  static const _platform = MethodChannel('app.ekdys/client');
  String? _token, _revision;
  PatchDocument? document;
  String? name, error;
  bool busy = false, _closed = false;
  bool get closed => _closed;
  _SaveMode? _mode;
  bool get supportsEditing => _mode != null;
  bool get savesCopy => _mode == _SaveMode.copy;
  bool copySaved = false;

  Future<void> _checkEditing() async {
    try {
      final mode = await _platform.invokeMethod<String>('reviewedDocumentMode');
      if (!_closed) {
        _mode = _SaveMode.values
            .where((value) => value.name == mode)
            .firstOrNull;
        notifyListeners();
      }
    } on MissingPluginException {
      // Patch review is still available without a revision-checked writer.
    } on PlatformException {
      // A temporarily unavailable writer cannot accept a document.
    }
  }

  final applied = <int>{}, skipped = <int>{};

  void retire() {
    if (_closed) return;
    _closed = true;
    document = null;
    final token = _token;
    if (token != null) unawaited(_release(token));
    _token = null;
    _revision = null;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      notifyListeners();
      dispose();
    });
  }

  Future<void> _run(Future<void> Function() work) async {
    if (_closed || busy) return;
    busy = true;
    error = null;
    notifyListeners();
    try {
      await work();
    } on FormatException catch (e) {
      error = e.message == 'document_mismatch' ? 'mismatch' : 'format';
    } on PlatformException catch (e) {
      error = switch (e.code) {
        'document_changed' => 'changed',
        'document_exists' => 'exists',
        'document_unknown' => 'unknown',
        _ => 'unavailable',
      };
      if (error == 'unknown' || error == 'changed') blocked = true;
    } on Exception {
      error = 'unavailable';
    } finally {
      busy = false;
      if (!_closed) notifyListeners();
    }
  }

  static Future<void> _release(String token) =>
      _platform.invokeMethod<void>('releaseReviewedDocument', token);
  Future<void> resetAfterConflict() => _run(() async {
    if (!blocked) return;
    if (_token case final token?) await _release(token);
    _token = null;
    document = null;
    _revision = null;
    name = null;
    applied.clear();
    skipped.clear();
    blocked = false;
  });

  Future<Map<String, Object?>?> _chooseSnapshot() async {
    try {
      return await _platform.invokeMapMethod<String, Object?>(
        'chooseReviewedDocument',
      );
    } on MissingPluginException {
      if (!savesCopy) rethrow;
      final file = await openFile();
      if (file == null || _closed) return null;
      final data = await readSelectedFile(
        file,
        limit: TextPatch.maxBytes,
        error: 'document_format',
      );
      return {'name': file.name, 'data': data};
    }
  }

  Future<void> choose() => _run(() async {
    if (!supportsEditing || document != null) return;
    final snapshot = await _chooseSnapshot();
    if (snapshot == null) return;
    final token = snapshot['token'];
    final bytes = snapshot['data'];
    try {
      if (_closed) return;
      final revision = snapshot['revision'];
      final fileName = snapshot['name'] ?? 'document.txt';
      final validHandle = switch (_mode) {
        _SaveMode.copy => token == null && revision == null,
        _SaveMode.inPlace =>
          token is String &&
              token.isNotEmpty &&
              revision is String &&
              revision.isNotEmpty,
        null => false,
      };
      if (!validHandle || fileName is! String || fileName.isEmpty) {
        throw PlatformException(code: 'document_unavailable');
      }
      if (bytes is! Uint8List ||
          bytes.isEmpty ||
          bytes.length > TextPatch.maxBytes) {
        throw const FormatException('document_format');
      }
      // Keep a BOM byte-exact. The text decoder otherwise strips it.
      final original = utf8.decode(bytes);
      if (bytes.length >= 3 &&
          bytes[0] == 0xef &&
          bytes[1] == 0xbb &&
          bytes[2] == 0xbf) {
        _bom = true;
      } else {
        _bom = false;
      }
      final bound = patch.bind(original);
      if (bound.matching.isEmpty) {
        throw const FormatException('document_mismatch');
      }
      document = bound;
      _revision = revision as String?;
      name = visibleManifestText(fileName);
      _token = token as String?;
    } finally {
      if (bytes is Uint8List) bytes.fillRange(0, bytes.length, 0);
      if (token is String && _token != token) await _release(token);
    }
  });
  bool _bom = false;
  bool blocked = false;

  Future<void> toggle(int index) => _run(() async {
    if (blocked ||
        document?.matching.contains(index) != true ||
        skipped.contains(index)) {
      return;
    }
    final next = Set.of(applied);
    if (!next.remove(index)) next.add(index);
    if (!savesCopy) await _saveOriginal(next);
    if (_closed) return;
    copySaved = false;
    applied
      ..clear()
      ..addAll(next);
  });

  Uint8List _encode(Set<int> selection) {
    final text = document!.render(selection);
    final bytes = utf8.encode(_bom ? '\uFEFF$text' : text);
    if (bytes.isEmpty || bytes.length > TextPatch.maxBytes) {
      bytes.fillRange(0, bytes.length, 0);
      throw const FormatException('document_format');
    }
    return bytes;
  }

  Future<void> _saveOriginal(Set<int> selection) async {
    final bytes = _encode(selection);
    try {
      final updated = await _platform.invokeMethod<String>(
        'saveReviewedDocument',
        {'token': _token, 'revision': _revision, 'data': bytes},
      );
      if (updated == null || updated.isEmpty) {
        throw PlatformException(code: 'document_unknown');
      }
      if (!_closed) _revision = updated;
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  }

  Future<void> saveCopy() => _run(() async {
    if (!savesCopy || document == null || applied.isEmpty) return;
    final file = name!;
    final safeName = !file.startsWith('.') && !file.contains(RegExp(r'[/\\:]'));
    final dot = file.lastIndexOf('.');
    final suggested = dot > 0
        ? '${file.substring(0, dot)}-edited${file.substring(dot)}'
        : '$file-edited';
    final saved = await saveSelectedFile(
      safeName && utf8.encode(suggested).length <= 64
          ? suggested
          : 'document-edited.txt',
      createOnly: true,
      read: () async => _encode(applied),
      current: () => !_closed,
      limit: TextPatch.maxBytes,
      error: 'document_format',
    );
    if (!_closed && saved) copySaved = true;
  });

  void skip(int index) {
    if (busy ||
        _closed ||
        index < 0 ||
        index >= patch.hunks.length ||
        applied.contains(index)) {
      return;
    }
    if (!skipped.remove(index)) skipped.add(index);
    notifyListeners();
  }
}
