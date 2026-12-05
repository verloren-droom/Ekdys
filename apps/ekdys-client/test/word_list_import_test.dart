import 'dart:convert';

import 'package:ekdys_client/widgets/server/word_list_import.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test(
    'imports bounded UTF-8 word lists without silently dropping entries',
    () {
      List<String> read(Object data) =>
          parseWordList(utf8.encode(jsonEncode(data)), items: 2, wordBytes: 6);
      expect(
        read({
          'words': ['测试', 'ab'],
        }),
        ['测试', 'ab'],
      );
      for (final data in [
        {
          'words': ['测试词'],
        },
        {
          'words': ['a', 'a'],
        },
        {
          'words': ['a', 'b', 'c'],
        },
        {
          'words': ['a\nb'],
        },
        {
          'words': [false],
        },
        {'words': [], 'extra': true},
      ]) {
        expect(() => read(data), throwsFormatException);
      }
      expect(
        () => parseWordList(
          utf8.encode('{"words":[],"words":["a"]}'),
          items: 2,
          wordBytes: 6,
        ),
        throwsFormatException,
      );
      expect(
        () => parseWordList([255], items: 2, wordBytes: 6),
        throwsFormatException,
      );
    },
  );
}
