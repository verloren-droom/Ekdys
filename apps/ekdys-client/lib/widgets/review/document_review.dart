import 'dart:convert';
import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter/services.dart';

import '../../display_text.dart';
import '../../platform/file_export.dart';
import '../../reviewed_file.dart';
import 'text_patch.dart';

/// Owned by the host workspace. The plugin cannot invoke these methods or see the file.
class DocumentReview extends ChangeNotifier {
  DocumentReview(this.source, this.patch) {
    unawaited(_checkEditing());
  }
  final String source;
  final TextPatch patch;
  ReviewedFile? _file;
  PatchDocument? document;
  String? name, error;
  bool busy = false, _closed = false;
  bool get closed => _closed;
  ReviewAccess? _mode;
  bool get supportsEditing => _mode != null;
  bool get savesCopy => _file?.savesCopy ?? _mode == ReviewAccess.copy;
  bool copySaved = false;

  Future<void> _checkEditing() async {
    try {
      final mode = await ReviewAccess.detect();
      if (!_closed) {
        _mode = mode;
        notifyListeners();
      }
    } on MissingPluginException {
      // Patch review is still available without a revision-checked writer.
    } on PlatformException {
      // A temporarily unavailable writer cannot accept a document.
    }
  }

  final applied = <int>{}, skipped = <int>{};

  void _close() {
    _closed = true;
    document = null;
    unawaited(_file?.close());
    _file = null;
  }

  @override
  void dispose() {
    _close();
    super.dispose();
  }

  void retire() {
    if (_closed) return;
    _close();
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

  Future<void> resetAfterConflict() => _run(() async {
    if (!blocked) return;
    final file = _file;
    _file = null;
    await file?.close();
    document = null;
    name = null;
    applied.clear();
    skipped.clear();
    blocked = false;
  });

  Future<void> choose() => _run(() async {
    if (document != null) return;
    final file = await _mode?.choose(() => !_closed);
    if (file == null) return;
    try {
      if (_closed) return;
      final bound = file.consume(_bind);
      if (bound.matching.isEmpty) {
        throw const FormatException('document_mismatch');
      }
      name = visibleManifestText(file.name);
      document = bound;
      _file = file;
    } finally {
      if (_file != file) await file.close();
    }
  });

  PatchDocument _bind(Uint8List bytes) {
    if (bytes.isEmpty || bytes.length > TextPatch.maxBytes) {
      throw const FormatException('document_format');
    }
    // Keep a BOM byte-exact. The text decoder otherwise strips it.
    _bom =
        bytes.length >= 3 &&
        bytes[0] == 0xef &&
        bytes[1] == 0xbb &&
        bytes[2] == 0xbf;
    return patch.bind(utf8.decode(bytes));
  }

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
      await _file!.save(bytes);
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
