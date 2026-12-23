import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/platform/attachment_export.dart';
import 'package:ekdys_client/platform/file_export.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('app.ekdys/client');
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  tearDown(() => messenger.setMockMethodCallHandler(channel, null));

  test('desktop export only replaces the original after a complete authorized write', () async {
    final directory = await Directory.systemTemp.createTemp(
      'ekdys-export-test-',
    );
    addTearDown(() => directory.delete(recursive: true));
    final file = File.fromUri(directory.uri.resolve('original.txt'));
    await file.writeAsString('original');
    for (final action in ['fail', 'cancel', 'stale', 'success']) {
      var active = true;
      Stream<Uint8List> input() async* {
        yield Uint8List.fromList([1, 2]);
        expect(await file.readAsString(), 'original');
        if (action == 'fail') throw const FileSystemException();
        if (action == 'cancel') active = false;
        yield Uint8List.fromList([3]);
        if (action == 'stale') active = false;
      }

      final saved = writeSelectedBlocks(file, input(), () => active);
      if (action == 'fail') {
        await expectLater(saved, throwsA(isA<FileSystemException>()));
      } else {
        expect(await saved, action == 'success');
      }
      expect(
        await file.readAsBytes(),
        action == 'success' ? [1, 2, 3] : 'original'.codeUnits,
      );
      expect(directory.listSync().single.path, file.path);
    }
  });

  test(
    'mobile export releases the destination on interruption and can restart',
    () async {
      var active = true;
      var sequence = 0;
      final released = <int>[];
      final writes = <(int, int, bool)>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        switch (call.method) {
          case 'chooseAttachmentDestination':
            return ++sequence;
          case 'writeAttachment':
            final fields = call.arguments as Map;
            writes.add((
              fields['token'],
              (fields['bytes'] as Uint8List).length,
              fields['more'] == true,
            ));
            if (sequence == 1) active = false;
          case 'releaseAttachmentDestination':
            released.add(call.arguments);
        }
        return null;
      });
      const block = AttachmentContent.blockBytes;
      final content = await AttachmentContent.capture(
        Stream.value(Uint8List(block + 9)),
        length: null,
        current: () => true,
      );
      addTearDown(content.close);
      for (var attempt = 0; attempt < 2; attempt++) {
        active = true;
        await saveAttachmentAs(
          'sample.txt',
          current: () => active,
          read: () async => content.share(),
        );
      }
      expect(writes, [(1, block, true), (2, block, true), (2, 9, false)]);
      expect(released, [1]);
      expect(await content.readAt(block, 9), Uint8List(9));
    },
  );

  test('mobile export waits for each receipt and the final receipt releases the grant', () async {
    final first = Completer<void>();
    final resume = Completer<void>();
    final original = Uint8List(AttachmentContent.blockBytes + 1)..last = 42;
    final calls = <String>[];
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call.method);
      if (call.method == 'chooseAttachmentDestination') return 9;
      expect(call.method, 'writeAttachment');
      final args = call.arguments as Map;
      expect(args['token'], 9);
      if (args['more'] == true) {
        expect(
          (args['bytes'] as Uint8List).length,
          AttachmentContent.blockBytes,
        );
        first.complete();
        await resume.future;
      } else {
        expect(args['bytes'], [42]);
      }
      return null;
    });
    final saving = saveSelectedContent(
      'sample.txt',
      current: () => true,
      read: () async => AttachmentContent.memory(original),
    );
    await first.future;
    await Future<void>.delayed(Duration.zero);
    expect(calls, ['chooseAttachmentDestination', 'writeAttachment']);
    expect(original.last, 42);
    resume.complete();
    expect(await saving, isTrue);
    expect(calls, [
      'chooseAttachmentDestination',
      'writeAttachment',
      'writeAttachment',
    ]);
    expect(original.last, 0);
  });

  test('release failure is visible on cancellation and preserves an earlier write error', () async {
    for (final cancel in [true, false]) {
      var current = true;
      var releases = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        switch (call.method) {
          case 'chooseAttachmentDestination':
            current = !cancel;
            return 1;
          case 'writeAttachment':
            throw PlatformException(code: 'write');
          case 'releaseAttachmentDestination':
            releases++;
            throw PlatformException(code: 'release');
          default:
            fail(call.method);
        }
      });
      await expectLater(
        saveSelectedContent(
          'sample.txt',
          read: () async => AttachmentContent.memory(Uint8List(1)),
          current: () => current,
        ),
        throwsA(
          isA<PlatformException>().having(
            (e) => e.code,
            'code',
            cancel ? 'release' : 'write',
          ),
        ),
      );
      expect(releases, 1);
    }
  });

  for (final scenario in [
    'saved',
    'cancelled',
    'stale selection',
    'stale read',
    'oversize',
    'write failure',
  ]) {
    test('selected file export - $scenario', () async {
      final events = <String>[];
      final bytes = Uint8List.fromList([1, 2]);
      var current = true;
      messenger.setMockMethodCallHandler(channel, (call) async {
        events.add(call.method);
        switch (call.method) {
          case 'chooseAttachmentDestination':
            expect(call.arguments, 'server-login.json');
            current = scenario != 'stale selection';
            return scenario == 'cancelled' ? null : 1;
          case 'writeAttachment':
            expect(call.arguments, {
              'token': 1,
              'bytes': [1, 2],
            });
            if (scenario == 'write failure') {
              throw PlatformException(code: 'attachment_save_failed');
            }
          case 'releaseAttachmentDestination':
            expect(call.arguments, 1);
          default:
            fail('unexpected ${call.method}');
        }
        return null;
      });
      final saving = saveSelectedFile(
        'server-login.json',
        current: () => current,
        read: () async {
          events.add('read');
          current = scenario != 'stale read';
          return bytes;
        },
        limit: scenario == 'oversize' ? 1 : 2,
        error: 'oversize',
      );
      if (scenario == 'oversize') {
        await expectLater(saving, throwsFormatException);
      } else if (scenario == 'write failure') {
        await expectLater(saving, throwsA(isA<PlatformException>()));
      } else {
        expect(await saving, scenario == 'saved');
      }
      final read = scenario != 'cancelled' && scenario != 'stale selection';
      expect(events, [
        'chooseAttachmentDestination',
        if (read) 'read',
        if (scenario == 'saved' || scenario == 'write failure')
          'writeAttachment',
        if (scenario != 'cancelled' && scenario != 'saved')
          'releaseAttachmentDestination',
      ]);
      expect(bytes, read ? [0, 0] : [1, 2]);
    });
  }
}
