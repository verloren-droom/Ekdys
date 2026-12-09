import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/local_attachment.dart';
import 'package:ekdys_client/selected_file.dart';
import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

class _SelectedFile extends XFile {
  _SelectedFile(this.stream, {String name = 'selected.json'}) : super(name);
  final Stream<Uint8List> stream;
  int reads = 0;

  @override
  Future<int> length() async => 2;
  @override
  Stream<Uint8List> openRead([int? start, int? end]) {
    reads++;
    return stream;
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('attachment reads start only after checking format and size', () async {
    final file = _SelectedFile(
      Stream.value(Uint8List.fromList([1, 2])),
      name: 'note.TXT',
    );
    for (final (formats, budget) in [
      (['pdf'], 2),
      (['txt'], 1),
    ]) {
      final unavailable = await readAttachmentFile(
        file,
        maxBytes: budget,
        formats: formats,
      );
      expect(unavailable.name, 'note.TXT');
      expect(unavailable.size, 2);
      expect(unavailable.bytes, isNull);
      expect(file.reads, 0);
    }
    final source = await readAttachmentFile(
      file,
      maxBytes: 2,
      formats: ['txt'],
    );
    final original = source.bytes!;
    expect(source.takeBytes(), same(original));
    source.clear();
    expect(original, [1, 2]);
    expect(source.takeBytes(), isNull);
    expect(file.reads, 1);
    original.fillRange(0, original.length, 0);
  });

  test('attachment reads start from an actual desktop file path', () async {
    final directory = await Directory.systemTemp.createTemp('ekdys-drop-');
    try {
      final file = File('${directory.path}${Platform.pathSeparator}notes.TXT');
      await file.writeAsString('Fixture');
      final selected = await readAttachmentFile(
        XFile(file.path),
        maxBytes: 7,
        formats: ['txt'],
      );
      expect(selected.name, 'notes.TXT');
      expect(selected.bytes, 'Fixture'.codeUnits);
      selected.clear();
    } finally {
      await directory.delete(recursive: true);
    }
  });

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
