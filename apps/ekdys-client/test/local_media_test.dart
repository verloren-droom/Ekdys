import 'dart:async';
import 'dart:io';
import 'dart:math' show min;
import 'dart:typed_data';

import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/media_input.dart';
import 'package:ekdys_client/local_media.dart';
import 'package:ekdys_client/media_source.dart';
import 'package:flutter_test/flutter_test.dart';

final class _Blocks implements MediaSource {
  _Blocks(this.bytes, {this.blockSize = 4096, int? size})
    : size = size ?? bytes.length;

  final Uint8List bytes;
  @override
  final int size;
  @override
  final int blockSize;
  @override
  bool isOpen = true;
  final reads = <(int, int)>[];
  final buffers = <Uint8List>[];
  Completer<void>? reading;

  @override
  Future<Uint8List> readAt(int position, int requested) async {
    reads.add((position, requested));
    await reading?.future;
    if (position >= bytes.length) return Uint8List(0);
    final count = min(requested, blockSize - position % blockSize);
    final buffer = bytes.sublist(position, min(position + count, bytes.length));
    buffers.add(buffer);
    return buffer;
  }
}

Map<String, dynamic> _read(int offset, int count) => {
  'status': 'media_input',
  'sequence': 1,
  'offset': offset,
  'bytes': count,
};

void main() {
  const timeout = Duration(seconds: 1);
  test('inspection borrows exactly the requested range and erases temporary copies', () async {
    for (final size in [1, 3, 7]) {
      final bytes = Uint8List.fromList(List.generate(16, (i) => i + 1));
      final source = _Blocks(bytes, blockSize: size);
      final input = MediaInput(source, () => true);
      expect(await input.read(_read(1, 11), timeout), bytes.sublist(1, 12));
      expect(source.buffers.expand((b) => b), everyElement(0));
      expect(bytes.first, 1);
    }
  });

  test('invalid pulls never reach the source and an empty read terminates the exchange', () async {
    final source = _Blocks(Uint8List(3), blockSize: 2, size: 40);
    final input = MediaInput(source, () => true);
    for (final bad in [
      _read(-1, 1),
      _read(0, 0),
      _read(1, 40),
      {..._read(0, 1), 'path': '/'},
    ]) {
      expect(() => input.read(bad, timeout), throwsFormatException);
    }
    expect(source.reads, isEmpty);
    await expectLater(
      input.read(_read(0, 8), timeout),
      throwsA(isA<CliOperationError>()),
    );
    expect(source.reads, [(0, 8), (2, 6), (3, 5)]);
    source.isOpen = false;
    source.reads.clear();
    await expectLater(
      input.read(_read(0, 8), timeout),
      throwsA(isA<CliOperationError>()),
    );
    expect(source.reads, isEmpty);
  });

  test(
    'timeouts and revocation erase late bytes without scheduling further reads',
    () async {
      for (final expired in [false, true]) {
        final source = _Blocks(Uint8List.fromList([1, 2, 3]), blockSize: 2)
          ..reading = Completer();
        final input = MediaInput(source, () => true);
        final result = expectLater(
          input.read(_read(0, 3), expired ? Duration.zero : timeout),
          throwsA(isA<CliOperationError>()),
        );
        if (expired) {
          await result;
        } else {
          source.isOpen = false;
        }
        source.reading!.complete();
        await result;
        await Future<void>.delayed(Duration.zero);
        expect(source.buffers.single, [0, 0]);
      }
    },
  );

  test('only a complete, correctly scoped response can create a player', () {
    final source = _Blocks(Uint8List(5));
    const audio = {'sequence': 2, 'status': 'media_info', 'audio': true};
    const video = {...audio, 'width': 128, 'height': 72};
    expect(
      LocalMedia.fromReply(source, LocalMediaFormat.audio, audio).aspectRatio,
      isNull,
    );
    expect(
      LocalMedia.fromReply(source, LocalMediaFormat.video, video).aspectRatio,
      16 / 9,
    );
    for (final bad in [
      audio,
      {...video, 'audio': 1},
      {...video, 'width': 1.0},
      {...video, 'height': 0},
      {...video, 'width': 65536},
      {...video, 'widgetId': 1},
      {...video, 'url': 'x'},
    ]) {
      expect(
        () => LocalMedia.fromReply(source, LocalMediaFormat.video, bad),
        throwsFormatException,
      );
    }
    expect(
      () => LocalMedia.fromReply(source, LocalMediaFormat.audio, {
        ...audio,
        'audio': false,
      }),
      throwsFormatException,
    );
    expect(
      () => LocalMedia.fromReply(source, LocalMediaFormat.audio, video),
      throwsFormatException,
    );
    expect(localMediaFormat('Test.M4A'), LocalMediaFormat.audio);
    expect(localMediaFormat('Test.MP4'), LocalMediaFormat.video);
  });

  final cli =
      Platform.environment['EKDYS_TEST_INSTALLED_CLI'] ??
      const String.fromEnvironment('EKDYS_TEST_CLI');
  test('real host inspects local media, drains a refusal and reuses the same GUI transport', () async {
    final runtime = CliConnection();
    addTearDown(() async {
      await runtime.close();
      runtime.dispose();
    });
    await runtime.connect(cli);
    expect(runtime.status, RuntimeStatus.ready);
    final process = runtime.processId;
    final video = File('../../tests/fixtures/media/playback.mp4')
        .readAsBytesSync();
    final audio = File('../../tests/fixtures/media/playback.m4a')
        .readAsBytesSync();
    Future<LocalMedia> inspect(
      MediaSource source,
      LocalMediaFormat format, {
      bool upload = false,
    }) => runtime.inspectMedia(
      source,
      format,
      upload: upload,
      current: () => true,
    );
    final bad = _Blocks(Uint8List(3), size: 500);
    await expectLater(
      inspect(bad, LocalMediaFormat.video),
      throwsA(
        isA<CliOperationError>().having(
          (e) => e.code,
          'code',
          'media_input_unavailable',
        ),
      ),
    );
    final selected = AttachmentContent.memory(video);
    addTearDown(selected.close);
    final info = await inspect(selected, LocalMediaFormat.video, upload: true);
    expect(info.content, same(selected));
    expect(info.aspectRatio, 16 / 9);
    expect(info.hasAudio, isFalse);
    await expectLater(
      inspect(selected, LocalMediaFormat.audio),
      throwsA(
        isA<CliOperationError>().having(
          (e) => e.code,
          'code',
          'media_unsupported',
        ),
      ),
    );
    final clip = _Blocks(audio, blockSize: 127);
    expect((await inspect(clip, LocalMediaFormat.audio)).hasAudio, isTrue);
    expect(runtime.status, RuntimeStatus.ready);
    expect(runtime.processId, process);
    expect(runtime.busy, isFalse);
  }, skip: cli.isEmpty ? 'Requires the selected CLI.' : false);
}
