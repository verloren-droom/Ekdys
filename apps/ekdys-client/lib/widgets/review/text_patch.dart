import 'dart:convert';

import '../../display_text.dart';

/// One fully counted, contextual unified diff for an existing text file.
class TextPatch {
  static const maxBytes = 1024 * 1024;
  TextPatch._(this.hunks);
  final List<TextHunk> hunks;
  static final _invisibleJoiner = RegExp('[\u200c\u200d]');
  static final _header = RegExp(
    r'^@@ -(\d{1,7})(?:,(\d{1,7}))? \+(\d{1,7})(?:,(\d{1,7}))? @@(?: .*)?$',
  );

  static TextPatch? parse(String source) {
    if (source.length > 4096 || source.trimRight().endsWith(' …')) return null;
    final lines = source.split('\n');
    for (final line in lines) {
      final display = line.replaceAll('\t', ' ');
      if (visibleManifestText(display) != display ||
          line.contains(_invisibleJoiner)) {
        return null;
      }
    }
    var i = 0;
    if (lines.first.startsWith('--- ')) {
      if (lines.length < 3 || !lines[1].startsWith('+++ ')) return null;
      final before = lines[0].substring(4), after = lines[1].substring(4);
      if (before == '/dev/null' ||
          after == '/dev/null' ||
          !(before == after ||
              (before.startsWith('a/') &&
                  after == 'b/${before.substring(2)}'))) {
        return null;
      }
      i = 2;
    }
    final hunks = <TextHunk>[];
    var oldEnd = 0, newEnd = 0;
    while (i < lines.length) {
      final match = _header.firstMatch(lines[i++]);
      if (match == null || hunks.length >= 12) return null;
      final start = int.parse(match[1]!) - 1,
          oldCount = int.parse(match[2] ?? '1');
      final next = int.parse(match[3]!) - 1,
          newCount = int.parse(match[4] ?? '1');
      if (start < oldEnd ||
          next < newEnd ||
          next - newEnd != start - oldEnd ||
          oldCount < 1 ||
          newCount < 1) {
        return null;
      }
      final body = <String>[], old = <String>[], updated = <String>[];
      while (i < lines.length && !lines[i].startsWith('@@ ')) {
        final line = lines[i++];
        if (line.isEmpty || ![' ', '-', '+'].contains(line[0])) return null;
        body.add(line);
        if (line[0] != '+') old.add(line.substring(1));
        if (line[0] != '-') updated.add(line.substring(1));
      }
      if (old.length != oldCount ||
          updated.length != newCount ||
          !body.any((s) => s.startsWith('+') || s.startsWith('-')) ||
          old.join('\n') == updated.join('\n')) {
        return null;
      }
      hunks.add(TextHunk(start, next, old, updated, body));
      oldEnd = start + oldCount;
      newEnd = next + newCount;
    }
    return hunks.isEmpty ? null : TextPatch._(hunks);
  }

  PatchDocument bind(String original) {
    if (original.contains('\u0000') ||
        utf8.encode(original).length > maxBytes) {
      throw const FormatException('document_format');
    }
    final crlf = original.contains('\r\n'), eol = crlf ? '\r\n' : '\n';
    final lines = original.split(eol);
    if (lines.any((s) => s.contains('\r') || s.contains('\n'))) {
      throw const FormatException('document_format');
    }
    final terminated = original.endsWith(eol);
    if (terminated) lines.removeLast();
    final matching = <int>{};
    for (final (i, hunk) in hunks.indexed) {
      if (hunk.start + hunk.before.length <= lines.length &&
          hunk.before.indexed.every(
            (entry) => lines[hunk.start + entry.$1] == entry.$2,
          )) {
        matching.add(i);
      }
    }
    return PatchDocument._(hunks, matching, lines, eol, terminated);
  }
}

/// One in-memory baseline for independent hunk decisions until the file revision changes.
class PatchDocument {
  PatchDocument._(
    this._hunks,
    this.matching,
    this._lines,
    this._eol,
    this._terminated,
  );
  final Set<int> matching;
  final List<TextHunk> _hunks;
  final List<String> _lines;
  final String _eol;
  final bool _terminated;
  String render(Set<int> selected) {
    if (!matching.containsAll(selected)) {
      throw const FormatException('document_mismatch');
    }
    final lines = List.of(_lines);
    for (final i in selected.toList()..sort((a, b) => b.compareTo(a))) {
      final h = _hunks[i];
      lines.replaceRange(h.start, h.start + h.before.length, h.after);
    }
    return lines.join(_eol) + (_terminated ? _eol : '');
  }
}

class TextHunk {
  const TextHunk(
    this.start,
    this.newStart,
    this.before,
    this.after,
    this.lines,
  );
  final int start, newStart;
  final List<String> before, after;
  final List<String> lines;
}
