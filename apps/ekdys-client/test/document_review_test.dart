import 'dart:convert';

import 'package:ekdys_client/widgets/review/document_review.dart';
import 'package:ekdys_client/widgets/review/text_patch.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('app.ekdys/client');
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  tearDown(() => messenger.setMockMethodCallHandler(channel, null));
  const diff = '@@ -1 +1 @@\n-a\n+A\n@@ -2 +2 @@\n-b\n+B';
  final patch = TextPatch.parse(diff)!;

  testWidgets(
    'review copy exports only selected hunks and preserves the original encoding',
    (tester) async {
      final events = <String>[];
      var cancel = true;
      messenger.setMockMethodCallHandler(channel, (call) async {
        events.add(call.method);
        switch (call.method) {
          case 'reviewedDocumentMode':
            return 'copy';
          case 'chooseReviewedDocument':
            return {
              'name': 'layout.txt',
              'data': utf8.encode('\uFEFFa\r\nb\r\n'),
            };
          case 'chooseAttachmentDestination':
            expect(call.arguments, 'layout.txt');
            return cancel ? null : 17;
          case 'writeAttachment':
            expect(call.arguments, {
              'token': 17,
              'bytes': utf8.encode('\uFEFFa\r\nB\r\n'),
            });
          case 'releaseAttachmentDestination':
            expect(call.arguments, 17);
          default:
            fail('Unexpected method ${call.method}');
        }
        return null;
      });
      final review = DocumentReview(diff, patch);
      await tester.pump();
      await review.choose();
      await review.toggle(0);
      await review.toggle(1);
      await review.toggle(0);
      expect(review.applied, {1});
      expect(events, ['reviewedDocumentMode', 'chooseReviewedDocument']);
      await review.saveCopy();
      expect(review.copySaved, isFalse);
      expect(review.applied, {1});
      cancel = false;
      await review.saveCopy();
      expect(review.copySaved, isTrue);
      expect(events.skip(2), [
        'chooseAttachmentDestination',
        'chooseAttachmentDestination',
        'writeAttachment',
        'releaseAttachmentDestination',
      ]);
      await review.toggle(1);
      expect(review.copySaved, isFalse);
      expect(review.applied, isEmpty);
      review.retire();
      await tester.pump();
    },
  );

  for (final failure in ['document_changed', 'document_unknown']) {
    testWidgets('review blocks replay and releases the file after $failure', (
      tester,
    ) async {
      var releases = 0, writes = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        switch (call.method) {
          case 'reviewedDocumentMode':
            return 'inPlace';
          case 'chooseReviewedDocument':
            return {
              'name': 'layout.txt',
              'data': utf8.encode('a\nb'),
              'token': 'file',
              'revision': 'one',
            };
          case 'saveReviewedDocument':
            writes++;
            final fields = call.arguments as Map;
            expect(fields['token'], 'file');
            expect(fields['revision'], writes == 1 ? 'one' : 'two');
            if (writes == 1) return 'two';
            throw PlatformException(code: failure);
          case 'releaseReviewedDocument':
            expect(call.arguments, 'file');
            releases++;
          default:
            fail('Unexpected method ${call.method}');
        }
        return null;
      });
      final review = DocumentReview(diff, patch);
      await tester.pump();
      await review.choose();
      await review.toggle(0);
      await review.toggle(1);
      expect(review.blocked, isTrue);
      expect(review.applied, {0});
      await review.toggle(1);
      expect(writes, 2);
      await review.resetAfterConflict();
      expect(review.document, isNull);
      expect(releases, 1);
      review.retire();
      await tester.pump();
      expect(releases, 1);
    });
  }
}
