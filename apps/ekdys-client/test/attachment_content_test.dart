import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:cryptography/cryptography.dart'
    show SecretBoxAuthenticationError;
import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/local_attachment.dart';
import 'package:flutter_test/flutter_test.dart';

const block = AttachmentContent.blockBytes;

Uint8List fixture(int length) =>
    Uint8List.fromList(List.generate(length, (i) => i % 251));

void main() {
  late Directory temp;
  setUp(() async {
    temp = await Directory.systemTemp.createTemp('ekdys-snapshot-test-');
  });
  tearDown(() async {
    try {
      expect(temp.listSync(), isEmpty);
    } finally {
      await temp.delete(recursive: true);
    }
  });

  Future<AttachmentContent> capture(
    Stream<Uint8List> data, {
    int? length,
    int? limit,
    bool Function()? current,
  }) => IOOverrides.runZoned(
    () => AttachmentContent.capture(
      data,
      length: length,
      limit: limit,
      current: current ?? () => true,
    ),
    getSystemTempDirectory: () => temp,
  );

  test(
    'unknown length keeps only the received bytes and wipes them on release',
    () async {
      for (final limit in [null, 13, block * 2]) {
        final content = await capture(
          Stream.fromIterable([fixture(2), fixture(7)]),
          limit: limit,
        );
        final view = content.bytes!;
        try {
          expect(view, [...fixture(2), ...fixture(7)]);
          expect(view.buffer.lengthInBytes, content.size);
          expect(temp.listSync(), isEmpty);
        } finally {
          await content.close();
        }
        expect(view, everyElement(0));
      }
    },
  );

  test(
    'an empty allowance rejects the selection before reading the source',
    () async {
      var reads = 0;
      Stream<Uint8List> input() async* {
        reads++;
        yield fixture(1);
      }

      for (final limit in [0, -1]) {
        await expectLater(
          capture(input(), limit: limit),
          throwsFormatException,
        );
      }
      expect(reads, 0);
    },
  );

  test('eviction before a read rejects the lost source and still closes the snapshot', () async {
    final content = await capture(Stream.value(fixture(block + 1)));
    await temp.listSync().single.delete(recursive: true);
    try {
      await expectLater(content.readAt(0, 1), throwsFormatException);
      await expectLater(content.blocks().drain<void>(), throwsFormatException);
    } finally {
      await content.close();
    }
    expect(content.isOpen, isFalse);
    expect(temp.listSync(), isEmpty);
  });

  test(
    'memory blocks borrow just the selected range and stay read-only',
    () async {
      final bytes = fixture(2 * block + 12);
      final view = Uint8List.sublistView(bytes, 3, bytes.length - 2);
      final content = AttachmentContent.memory(view);
      final lengths = <int>[];
      var offset = 0;
      try {
        await for (final chunk in content.blocks()) {
          lengths.add(chunk.length);
          expect(chunk.offsetInBytes, view.offsetInBytes + offset);
          expect(chunk.first, view[offset]);
          expect(() => chunk[0] = 0, throwsUnsupportedError);
          offset += chunk.length;
        }
        expect(lengths, [block, block, 7]);
      } finally {
        await content.close();
      }
      expect(bytes[2], 2);
      expect(view.every((b) => b == 0), isTrue);
      expect(bytes.last, (bytes.length - 1) % 251);
    },
  );

  for (final size in [block - 1, block, block + 1, 2 * block, 1152001]) {
    test('stream and seek across irregular chunks of $size bytes', () async {
      final input = fixture(size);
      final content = await capture(
        Stream.fromIterable([
          Uint8List.sublistView(input, 0, 27),
          Uint8List(0),
          Uint8List.sublistView(input, 27),
        ]),
        length: size.isEven ? size : null,
      );
      try {
        expect(content.digest, sha256.convert(input).toString());
        expect(content.bytes != null, size <= block);
        if (content.bytes case final bytes?) {
          expect(() => bytes[0] = 1, throwsUnsupportedError);
        }
        final positions = [size - 1, 1, if (size > block) block, 0, block - 2];
        final reads = await Future.wait(
          positions.map((p) => content.readAt(p, 17)),
        );
        for (final (i, pos) in positions.indexed) {
          final end = (pos + 17).clamp(
            0,
            ((pos ~/ block + 1) * block).clamp(0, size),
          );
          expect(reads[i], input.sublist(pos, end));
        }
        await expectLater(content.readAt(size, 1), throwsFormatException);
        final digest = await sha256.bind(content.blocks()).single;
        expect(digest.toString(), content.digest);
      } finally {
        await content.close();
      }
    });
  }

  test(
    'UTF-8 pages retain split code points and validate the entire selection',
    () async {
      final input = '${'A' * (block - 1)}🎵${'B' * (block - 5)}中文';
      final bytes = utf8.encode(input);
      final content = await capture(Stream.value(bytes));
      try {
        await validateAttachmentFile('document.txt', content);
        final preview = await attachmentTextPreview(content);
        final last = await attachmentTextPage(preview.source!, 2);
        final middle = await attachmentTextPage(preview.source!, 1);
        expect(preview.first + middle + last, input);
      } finally {
        await content.close();
      }
      bytes.last = 0;
      final broken = await capture(Stream.value(bytes));
      try {
        await expectLater(
          validateAttachmentFile('document.csv', broken),
          throwsFormatException,
        );
      } finally {
        await broken.close();
      }
    },
  );

  test('clipboard text splits at the same UTF-8 boundaries as files', () async {
    final first = '${'a' * (block - 1)}🎵';
    final content = AttachmentContent.memory(utf8.encode('$first中文'));
    try {
      final preview = await attachmentTextPreview(content);
      expect(preview.first, first);
      expect(await attachmentTextPage(preview.source!, 1), '中文');
    } finally {
      await content.close();
    }
  });

  test('a complete text page never opens the next encrypted block', () async {
    final first = '\uFEFF${'A' * (block - 6)}中';
    final content = await capture(Stream.value(utf8.encode('$first\nnext')));
    try {
      final file = temp.listSync(recursive: true).whereType<File>().single;
      final writer = await file.open(mode: FileMode.append);
      try {
        await writer.truncate(await writer.length() - 1);
      } finally {
        await writer.close();
      }
      expect(await attachmentTextPage(content, 0), first.substring(1));
      await expectLater(attachmentTextPage(content, 1), throwsFormatException);
    } finally {
      await content.close();
    }
  });

  test('text pages preserve internal BOMs and every UTF-8 split', () async {
    for (final scalar in ['é', '中', '🎵']) {
      for (var split = 0; split < utf8.encode(scalar).length; split++) {
        final prefix = 'A' * (block - split);
        final text = '$prefix$scalar\uFEFF尾';
        final content = await capture(Stream.value(utf8.encode(text)));
        try {
          final first = await attachmentTextPage(content, 0);
          final second = await attachmentTextPage(content, 1);
          expect(first + second, text);
        } finally {
          await content.close();
        }
      }
    }
  });

  test('invalid lengths, cancellation and stream failures release partial snapshots', () async {
    final input = fixture(block + 3);
    for (final length in [0, block, 9007199254740991]) {
      await expectLater(
        capture(Stream.value(input), length: length),
        throwsFormatException,
      );
    }
    await expectLater(capture(const Stream.empty()), throwsFormatException);
    await expectLater(
      capture(Stream.value(input), limit: block),
      throwsFormatException,
    );
    var active = true;
    Stream<Uint8List> interrupted(bool cancel) async* {
      yield input;
      if (!cancel) throw const FileSystemException();
      active = false;
      yield input;
    }

    await expectLater(
      capture(interrupted(false)),
      throwsA(isA<FileSystemException>()),
    );
    await expectLater(
      capture(interrupted(true), current: () => active),
      throwsFormatException,
    );
    expect(temp.listSync(), isEmpty);
    await (await capture(Stream.value(input))).close();
  });

  test(
    'independent handles release the snapshot after the last reader',
    () async {
      final input = fixture(block * 2 + 9);
      final preview = await capture(Stream.value(input));
      final copy = preview.share();
      final save = preview.share();
      expect(temp.listSync(recursive: true).whereType<File>(), hasLength(1));
      final positions = [block, 0, block * 2];
      final results = await Future.wait([
        for (final (i, handle) in [preview, copy, save].indexed)
          handle.readAt(positions[i], 9),
      ]);
      for (final (i, pos) in positions.indexed) {
        expect(results[i], input.sublist(pos, pos + 9));
      }
      await copy.close();
      final iterator = StreamIterator(save.blocks());
      expect(await iterator.moveNext(), isTrue);
      await preview.close();
      await preview.close();
      expect(preview.share, throwsStateError);
      expect(await iterator.moveNext(), isTrue);
      expect(iterator.current, input.sublist(block, block * 2));
      final closing = save.close();
      expect(temp.listSync(), isNotEmpty);
      await iterator.cancel();
      await closing;
      expect(temp.listSync(), isEmpty);
    },
  );

  test('sharing in-memory content wipes it on the final close', () async {
    final bytes = fixture(41);
    final owner = AttachmentContent.memory(bytes);
    final child = owner.share();
    await owner.close();
    expect(owner.bytes, isNull);
    expect(child.bytes, fixture(41));
    await child.close();
    expect(bytes, everyElement(0));
  });

  test(
    'closing a handle cancels its queued seeks and preserves peers',
    () async {
      final input = fixture(2 * block + 1);
      final owner = await capture(Stream.value(input));
      final preview = owner.share();
      final reads = [
        for (final offset in [0, block, 0, 2 * block, block])
          expectLater(preview.readAt(offset, 1), throwsFormatException),
      ];
      final closed = preview.close();
      expect(preview.close(), same(closed));
      expect(preview.share, throwsStateError);
      await Future.wait([...reads, closed]);
      expect(preview.size, input.length);
      expect(preview.bytes, isNull);
      expect(() => preview.digest, throwsStateError);
      expect(await owner.readAt(block, 1), [input[block]]);
      await owner.close();
      expect(temp.listSync(), isEmpty);
    },
  );

  test(
    'closing waits for active readers and wipes the last borrowed block',
    () async {
      final content = await capture(Stream.value(fixture(block + 1)));
      final iterator = StreamIterator(content.blocks());
      expect(await iterator.moveNext(), isTrue);
      final borrowed = iterator.current;
      expect(() => borrowed[0] = 1, throwsUnsupportedError);
      final closing = content.close();
      expect(content.close(), same(closing));
      expect(borrowed[1], 1);
      await iterator.cancel();
      await closing;
      expect(borrowed.every((v) => v == 0), isTrue);
      await expectLater(content.blocks().drain<void>(), throwsStateError);
      await expectLater(content.readAt(0, 1), throwsFormatException);
    },
  );

  for (final size in [32, block + 1]) {
    test(
      'borrowed $size byte view is read-only and released on failure',
      () async {
        final original = fixture(size);
        final content = await capture(Stream.value(original));
        final started = Completer<void>();
        final finish = Completer<void>();
        late Uint8List borrowed;
        final reading = content.withBytes<void>((bytes) async {
          borrowed = bytes;
          started.complete();
          await finish.future;
          throw const FormatException('consumer failed');
        });
        await started.future;
        final closing = content.close();
        await Future<void>.delayed(Duration.zero);
        expect(borrowed, orderedEquals(original));
        expect(() => borrowed[0] = 7, throwsUnsupportedError);
        finish.complete();
        await expectLater(reading, throwsFormatException);
        await closing;
        expect(borrowed.every((value) => value == 0), isTrue);
        await expectLater(
          content.withBytes((_) async => true),
          throwsStateError,
        );
      },
    );
  }

  test(
    'swapped, corrupted and truncated encrypted blocks fail before delivery',
    () async {
      final input = fixture(2 * block);
      final content = await capture(Stream.value(input));
      try {
        final file = temp.listSync(recursive: true).whereType<File>().single;
        final encoded = await file.readAsBytes();
        expect(encoded.sublist(0, 32), isNot(input.sublist(0, 32)));
        final half = encoded.length ~/ 2;
        await file.writeAsBytes(encoded.sublist(half));
        await expectLater(
          content.blocks().first,
          throwsA(isA<SecretBoxAuthenticationError>()),
        );
        encoded[half - 1] ^= 1;
        await file.writeAsBytes(encoded);
        await expectLater(
          content.readAt(0, 1),
          throwsA(isA<SecretBoxAuthenticationError>()),
        );
        await file.writeAsBytes(encoded.sublist(0, half - 1));
        await expectLater(content.readAt(0, 1), throwsFormatException);
        await expectLater(
          content.withBytes((_) async => fail('incomplete snapshot delivered')),
          throwsFormatException,
        );
      } finally {
        await content.close();
      }
    },
  );
}
