import 'dart:async';

import 'package:ekdys_client/selected_file.dart';
import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

class _SelectedFile extends XFile {
  _SelectedFile(this.stream) : super('selected.json');
  final Stream<Uint8List> stream;

  @override
  Future<int> length() async => 2;
  @override
  Stream<Uint8List> openRead([int? start, int? end]) => stream;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('native profile selection preserves cancellation, rejection and the byte budget', () async {
    const channel = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final replies = <Object?>[
      null,
      PlatformException(code: 'picker_denied'),
      Uint8List(3),
      Uint8List.fromList([1, 2]),
    ];
    messenger.setMockMethodCallHandler(channel, (call) async {
      expect(call.method, 'selectServerProfile');
      final reply = replies.removeAt(0);
      if (reply is PlatformException) throw reply;
      return reply;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    Future<Uint8List?> pick() => pickServerProfileFile(limit: 2);
    expect(await pick(), isNull);
    await expectLater(
      pick(),
      throwsA(
        isA<PlatformException>().having((e) => e.code, 'code', 'picker_denied'),
      ),
    );
    await expectLater(pick(), throwsFormatException);
    expect(await pick(), [1, 2]);
    expect(replies, isEmpty);
  });

  test(
    'an incomplete selection releases its reader and a fresh file succeeds',
    () async {
      final stalled = StreamController<Uint8List>();
      var cancelled = false;
      stalled.onCancel = () {
        cancelled = true;
      };
      final rejected = expectLater(
        readSelectedFile(
          _SelectedFile(stalled.stream),
          limit: 2,
          error: 'size',
        ),
        throwsA(isA<TimeoutException>()),
      );
      stalled.add(Uint8List.fromList([1]));
      await rejected;
      expect(cancelled, isTrue);
      await stalled.close();

      for (final bytes in [
        [1],
        [1, 2, 3],
        [1, 2],
      ]) {
        final file = _SelectedFile(Stream.value(Uint8List.fromList(bytes)));
        final result = readSelectedFile(file, limit: 2, error: 'size');
        if (bytes.length == 2) {
          expect(await result, bytes);
        } else {
          await expectLater(result, throwsFormatException);
        }
      }
    },
  );
}
