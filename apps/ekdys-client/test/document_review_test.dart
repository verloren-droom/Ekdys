import 'dart:convert';
import 'dart:io';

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
            expect(call.arguments, 'layout-edited.txt');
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

  test(
    'review copy keeps the desktop selection after a name conflict',
    () async {
      final folder = Directory.systemTemp.createTempSync('ekdys-review-');
      addTearDown(() => folder.deleteSync(recursive: true));
      final original = File('${folder.path}/layout.txt')
        ..writeAsStringSync('a\nb');
      const picker = MethodChannel('plugins.flutter.io/file_selector');
      addTearDown(() => messenger.setMockMethodCallHandler(picker, null));
      var writes = 0;
      messenger.setMockMethodCallHandler(picker, (call) async {
        if (call.method == 'openFile') return [original.path];
        expect(call.method, 'getSavePath');
        return writes == 0 ? original.path : '${folder.path}/layout-edited.txt';
      });
      messenger.setMockMethodCallHandler(channel, (call) async {
        switch (call.method) {
          case 'reviewedDocumentMode':
            return 'local';
          case 'openReviewedDocument':
            expect(call.arguments, [original.path]);
            return ['', original.readAsBytesSync()];
          case 'chooseAttachmentDestination':
            throw MissingPluginException();
          case 'writeDocumentCopy':
            final fields = call.arguments as List;
            expect(fields.last, utf8.encode('A\nb'));
            if (++writes == 1) {
              expect(fields.first, original.path);
              throw PlatformException(code: 'document_exists');
            }
            expect(fields.first, '${folder.path}/layout-edited.txt');
            return null;
          default:
            fail('Unexpected method ${call.method}');
        }
      });
      final review = DocumentReview(diff, patch);
      addTearDown(review.dispose);
      await Future<void>.delayed(Duration.zero);
      await review.choose();
      await review.toggle(0);
      await review.saveCopy();
      expect(review.error, 'exists');
      expect(review.applied, {0});
      expect(original.readAsStringSync(), 'a\nb');
      await review.saveCopy();
      expect(writes, 2);
      expect(review.copySaved, isTrue);
      expect(review.error, isNull);
    },
  );

  test(
    'desktop revisions stay bound to the chosen file through apply and undo',
    () async {
      const picker = MethodChannel('plugins.flutter.io/file_selector');
      const path = '/selected/layout.txt';
      messenger.setMockMethodCallHandler(picker, (call) async => [path]);
      addTearDown(() => messenger.setMockMethodCallHandler(picker, null));
      var writes = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        switch (call.method) {
          case 'reviewedDocumentMode':
            return 'local';
          case 'openReviewedDocument':
            expect(call.arguments, [path]);
            return ['first', utf8.encode('\uFEFFa\r\nb\r\n')];
          case 'saveReviewedDocument':
            writes++;
            expect(call.arguments, [
              path,
              writes == 1 ? 'first' : 'second',
              utf8.encode(
                writes == 1 ? '\uFEFFA\r\nb\r\n' : '\uFEFFa\r\nb\r\n',
              ),
            ]);
            if (writes == 1) return 'second';
            throw PlatformException(code: 'document_changed');
          default:
            fail('Unexpected method');
        }
      });
      final review = DocumentReview(diff, patch);
      addTearDown(review.dispose);
      await Future<void>.delayed(Duration.zero);
      await review.choose();
      expect(review.savesCopy, isFalse);
      await review.toggle(0);
      await review.toggle(0);
      await review.toggle(1);
      expect(writes, 2);
      expect(review.blocked, isTrue);
      expect(review.applied, {0});
      await review.resetAfterConflict();
      expect(review.document, isNull);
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
