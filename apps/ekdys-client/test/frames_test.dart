import 'dart:async';
import 'dart:typed_data';

import 'package:ekdys_client/cli_frames.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test(
    'closing a reader discards buffered frames before the next read',
    () async {
      final first = encodeFrame({'sequence': 1});
      final second = encodeFrame({'sequence': 2});
      final reader = FrameReader(Stream.value([...first, ...second]));
      expect(await reader.read(), {'sequence': 1});
      expect(reader.atFrameBoundary, isFalse);
      await reader.close();
      await expectLater(reader.read(), throwsFormatException);
      expect(await reader.readBytes(12, allowEnd: true), isEmpty);
      expect(reader.atFrameBoundary, isTrue);
    },
  );

  test(
    'concurrent reader shutdown waits for one pending stream cancellation',
    () async {
      final release = Completer<void>();
      final source = StreamController<List<int>>(
        onCancel: () => release.future,
      );
      final reader = FrameReader(source.stream);
      final pending = reader.readBytes(12, allowEnd: true);
      final first = reader.close();
      final second = reader.close();
      var closed = false;
      second.then((_) => closed = true);
      await Future<void>.delayed(Duration.zero);
      final early = closed;
      release.complete();
      await Future.wait([first, second]);
      await source.close();
      expect(await pending, isEmpty);
      expect(early, isFalse);
      expect(closed, isTrue);
    },
  );

  test(
    'split headers and coalesced frames preserve boundaries and UTF-8',
    () async {
      final a = encodeFrame({'text': '你好'});
      final b = encodeFrame({'sequence': 2});
      final reader = FrameReader(
        Stream.fromIterable([
          a.sublist(0, 1),
          a.sublist(1, 5),
          [...a.sublist(5), ...b],
        ]),
      );
      expect(await reader.read(), {'text': '你好'});
      expect(await reader.read(), {'sequence': 2});
      await expectLater(reader.read(), throwsFormatException);
      await reader.close();
    },
  );
  test('duplicate escaped keys, excessive nesting and invalid Unicode are rejected', () async {
    for (final source in [
      r'{"sequence":1,"sequence":2}',
      r'{"view":{"text":"first","\u0074ext":"second"}}',
      r'{"text":"\ud800"}',
      '{"nested":${'[' * 8}0${']' * 8}}',
    ]) {
      final bytes = source.codeUnits;
      final prefix = ByteData(4)..setUint32(0, bytes.length);
      final reader = FrameReader(
        Stream.value([...prefix.buffer.asUint8List(), ...bytes]),
      );
      await expectLater(reader.read(), throwsFormatException);
      await reader.close();
    }
  });
  test('oversized, malformed and truncated output fail closed', () async {
    for (final bytes in [
      [0, 0, 64, 1],
      [0, 0, 0, 0],
      [0, 0, 0, 4, 123],
      [0, 0, 0, 1, 255],
    ]) {
      final reader = FrameReader(Stream.value(bytes));
      await expectLater(reader.read(), throwsFormatException);
      await reader.close();
    }
    final oversized = ByteData(4)..setUint32(0, 0xffffffff);
    final reader = FrameReader(Stream.value(oversized.buffer.asUint8List()));
    await expectLater(reader.read(), throwsFormatException);
    await reader.close();
  });
}
