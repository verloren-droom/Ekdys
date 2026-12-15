import 'package:ekdys_client/file_export.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('app.ekdys/client');
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  tearDown(() => messenger.setMockMethodCallHandler(channel, null));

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
        if (scenario != 'cancelled') 'releaseAttachmentDestination',
      ]);
      expect(bytes, read ? [0, 0] : [1, 2]);
    });
  }
}
