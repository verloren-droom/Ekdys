import 'package:ekdys_client/widgets/review/text_patch.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test(
    'independent hunk selection and undo preserve CRLF and final newline',
    () {
      final patch = TextPatch.parse(
        '--- a/layout.txt\n+++ b/layout.txt\n@@ -1,2 +1,3 @@\n a\n-b\n+B\n+more\n@@ -4 +5 @@\n-d\n+D',
      )!;
      for (final eol in ['\n', '\r\n']) {
        for (final ending in [eol, '']) {
          String join(List<String> l) => l.join(eol) + ending;
          final base = join(['a', 'b', 'c', 'd']);
          expect(patch.bind(base).render({1}), join(['a', 'b', 'c', 'D']));
          expect(
            patch.bind(base).render({0, 1}),
            join(['a', 'B', 'more', 'c', 'D']),
          );
          expect(
            patch.bind(base).render({0}),
            join(['a', 'B', 'more', 'c', 'd']),
          );
          expect(patch.bind(base).render({}), base);
        }
      }
      final partial = patch.bind('a\nb\nc\nexternal');
      expect(partial.render({0}), 'a\nB\nmore\nc\nexternal');
      expect(() => partial.render({1}), throwsFormatException);
    },
  );
  test('editing a tab-indented line preserves the tab and refuses invisible changes', () {
    final proposal = '@@ -1 +1 @@\n-\tbefore\n+\tafter';
    expect(TextPatch.parse(proposal)!.bind('\tbefore').render({0}), '\tafter');
    expect(
      TextPatch.parse(proposal.replaceFirst('after', 'aft\u202eer')),
      isNull,
    );
  });
  test('invalid, overlapping, truncated and multi-file edits cannot apply', () {
    for (final malformed in [
      '@@ -1,2 +1 @@\n-a\n+A',
      '@@ -1 +1 @@\n-a\n+A\n@@ -1 +1 @@\n-b\n+B',
      '--- /dev/null\n+++ b/new\n@@ -1 +1 @@\n-a\n+A',
      '--- a/file\n+++ b/renamed\n@@ -1 +1 @@\n-a\n+A',
      '@@ -1 +1 @@\n-a\n+A\n--- a/next\n+++ b/next',
      '@@ -1 +1 @@\n-a\n+A …',
    ]) {
      expect(TextPatch.parse(malformed), isNull, reason: malformed);
    }
  });
}
