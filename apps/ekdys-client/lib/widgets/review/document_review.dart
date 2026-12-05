import 'dart:convert';
import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter/services.dart';

import 'text_patch.dart';

/// Owned by the host workspace. The plugin cannot invoke these methods or see the file.
class DocumentReview extends ChangeNotifier {
  DocumentReview(this.source, this.patch);
  final String source;
  final TextPatch patch;
  static const _platform = MethodChannel('app.ekdys/client');
  String? _token, _revision;
  PatchDocument? document;
  String? name, error;
  bool busy = false, _closed = false;
  bool get closed => _closed;
  final applied = <int>{}, skipped = <int>{};

  void retire() {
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

  Future<void> choose() => _run(() async {
    if (_token != null) return;
    final snapshot = await _platform.invokeMapMethod<String, dynamic>(
      'chooseReviewedDocument',
    );
    if (snapshot == null) return;
    final token = snapshot['token'] as String;
    try {
      if (_closed) return;
      final bytes = snapshot['data'], revision = snapshot['revision'];
      if (bytes is! Uint8List ||
          revision is! String ||
          bytes.length > 1024 * 1024) {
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
      _revision = revision;
      name = snapshot['name'] as String;
      _token = token;
    } finally {
      if (_token != token) await _release(token);
    }
  });
  bool _bom = false;
  bool blocked = false;

  Future<void> toggle(int index) => _run(() async {
    if (blocked ||
        _token == null ||
        index < 0 ||
        index >= patch.hunks.length ||
        skipped.contains(index)) {
      return;
    }
    final next = Set.of(applied);
    if (!next.remove(index)) next.add(index);
    final text = document!.render(next);
    final updated = await _platform.invokeMethod<String>(
      'saveReviewedDocument',
      {
        'token': _token,
        'revision': _revision,
        'data': Uint8List.fromList(utf8.encode(_bom ? '\uFEFF$text' : text)),
      },
    );
    if (_closed) return;
    if (updated == null) throw const FormatException('document_format');
    _revision = updated;
    applied
      ..clear()
      ..addAll(next);
  });

  void skip(int index) {
    if (busy || _closed || applied.contains(index)) return;
    if (!skipped.remove(index)) skipped.add(index);
    notifyListeners();
  }
}
