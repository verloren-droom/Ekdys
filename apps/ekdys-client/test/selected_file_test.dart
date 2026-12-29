import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/platform/attachment_picker.dart';
import 'package:ekdys_client/platform/selected_file.dart';
import 'package:ekdys_client/platform/theme_picker.dart';
import 'package:file_selector/file_selector.dart';
import 'package:flutter/foundation.dart' show FlutterError, FlutterErrorDetails;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

class _SelectedFile extends XFile {
  _SelectedFile(this.stream, {String name = 'selected.json'}) : super(name);
  final Stream<Uint8List> stream;
  int reads = 0;
  int lengthChecks = 0;

  @override
  Future<int> length() async {
    lengthChecks++;
    return 2;
  }

  @override
  Stream<Uint8List> openRead([int? start, int? end]) {
    reads++;
    return stream;
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('a rejected selection clears native error buffers', () async {
    final bytes = Uint8List.fromList([1, 2, 3]);
    await expectLater(
      fileSelection<void>(() async {
        throw PlatformException(code: 'denied', details: {'bytes': bytes});
      }),
      throwsA(isA<SelectionFailure>()),
    );
    expect(bytes, [0, 0, 0]);
  });

  test(
    'normalizing a native failure preserves its original Dart stack',
    () async {
      final trace = StackTrace.current;
      final error = PlatformException(
        code: 'unreadable',
        message: 'private path',
      );
      try {
        await fileSelection<void>(() => Future.error(error, trace));
        fail('expected a rejected selection');
      } on SelectionFailure catch (failure, stack) {
        expect(failure, SelectionFailure.failed);
        expect(stack.toString(), trace.toString());
      }
    },
  );

  test('failure to cancel a stream does not replace a failed read or a cancellation', () async {
    final previous = FlutterError.onError;
    final errors = <FlutterErrorDetails>[];
    FlutterError.onError = errors.add;
    addTearDown(() => FlutterError.onError = previous);
    for (final cancelled in [false, true]) {
      final chunks = StreamController<Uint8List>(
        onCancel: () async => throw StateError('private path'),
      );
      var active = true;
      final read = readSelectedFile(
        _SelectedFile(chunks.stream),
        limit: 2,
        error: 'size',
        current: () => active,
      );
      await Future<void>.delayed(Duration.zero);
      active = !cancelled;
      chunks.add(Uint8List(3));
      if (cancelled) {
        expect(await read, isNull);
      } else {
        await expectLater(read, throwsFormatException);
      }
      await chunks.close();
    }
    expect(errors, hasLength(2));
    for (final error in errors) {
      expect(
        error.exceptionAsString(),
        contains('file_selection_cancel_failed'),
      );
      expect(error.toString(), isNot(contains('private path')));
      expect(error.stack, isNotNull);
    }
  });

  test('theme selection and clipboard copy hide platform errors', () async {
    const client = MethodChannel('app.ekdys/client');
    const picker = MethodChannel('plugins.flutter.io/file_selector');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    Future<Object?> handle(MethodCall call) async {
      if (call.method == 'attachmentClipboardLimit') return 128;
      throw PlatformException(code: 'denied', message: 'private path');
    }

    messenger.setMockMethodCallHandler(client, handle);
    messenger.setMockMethodCallHandler(picker, handle);
    addTearDown(() {
      messenger.setMockMethodCallHandler(client, null);
      messenger.setMockMethodCallHandler(picker, null);
    });
    final clipboard = (await AttachmentClipboard.detect())!;
    await expectLater(
      clipboard.copy('note.txt', Uint8List(1)),
      throwsA(isA<SelectionFailure>()),
    );
    await expectLater(
      selectThemeFiles(current: () => true),
      throwsA(isA<SelectionFailure>()),
    );
  });

  test(
    'inline files follow the same format and byte limits as streamed files',
    () async {
      final jpeg = Uint8List.fromList([255, 216, 255]);
      final large = Uint8List.fromList([1, 2, 3, 4]);
      final disabled = Uint8List.fromList([5, 6]);
      final files = await readAttachmentSources(
        [
          {'bytes': jpeg},
          {'name': 'large.txt', 'bytes': large},
          {'name': 'disabled.pdf', 'bytes': disabled},
        ],
        maxBytes: 3,
        maxCount: 3,
        formats: ['jpeg', 'txt'],
        current: () => true,
      );
      expect(files.first.name, 'image.jpg');
      expect(files.first.bytes, [255, 216, 255]);
      expect(files.skip(1).map((file) => (file.name, file.size)), [
        ('large.txt', 4),
        ('disabled.pdf', 2),
      ]);
      expect(files.skip(1).every((file) => file.content == null), isTrue);
      expect(large, [0, 0, 0, 0]);
      expect(disabled, [0, 0]);
      await Future.wait(files.map((file) => file.clear()));
      expect(jpeg, [0, 0, 0]);
    },
  );

  test(
    'dropped profiles enforce the picker budget and transfer bytes once',
    () async {
      final bytes = Uint8List.fromList([1, 2, 3]);
      final rejected = DroppedFile.bytes(bytes);
      await expectLater(
        readDroppedProfile(rejected, limit: 2, current: () => true),
        throwsFormatException,
      );
      expect(bytes, [0, 0, 0]);
      final selected = DroppedFile.bytes(Uint8List.fromList([3, 4]));
      final data = await readDroppedProfile(
        selected,
        limit: 2,
        current: () => true,
      );
      selected.clear();
      expect(data, [3, 4]);
      await expectLater(
        readDroppedProfile(selected, limit: 2, current: () => true),
        throwsFormatException,
      );
      clearSelectedBytes(data);
    },
  );

  test('only plugin drops can open a directory', () async {
    final directory = DroppedFile.path(Directory.current.path, directory: true);
    await expectLater(
      readDroppedTheme(directory, current: () => true),
      throwsFormatException,
    );
    await expectLater(
      readDroppedProfile(directory, limit: 4, current: () => true),
      throwsFormatException,
    );
    await expectLater(
      readDroppedAttachment(
        directory,
        maxBytes: 4,
        formats: ['txt'],
        current: () => true,
      ),
      throwsFormatException,
    );
  });

  test(
    'attachment drops release the original grant after a short read',
    () async {
      const channel = MethodChannel('app.ekdys/client');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      var reads = 0;
      var releases = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'readAttachmentSource') {
          expect(call.arguments[0], 37);
          return ++reads == 1 ? Uint8List.fromList([67, 68]) : null;
        }
        expect(call.method, 'releaseAttachmentSources');
        expect(call.arguments, [37]);
        releases++;
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final drop = DroppedFile.files({
        'source': 37,
        'name': 'notes.txt',
        'size': 2,
      });
      final files = await readDroppedAttachment(
        drop,
        maxBytes: 4,
        formats: ['txt'],
        current: () => true,
      );
      drop.clear();
      expect(files.single.bytes, [67, 68]);
      await files.single.clear();
      expect(releases, 1);
    },
  );

  test('an expired theme import never opens remaining files', () async {
    var current = true;
    Stream<Uint8List> chunks() async* {
      yield Uint8List.fromList([123, 125]);
      current = false;
    }

    final first = _SelectedFile(chunks());
    final next = _SelectedFile(const Stream.empty());
    expect(
      await readThemeFiles([first, next], current: () => current),
      isEmpty,
    );
    expect(first.reads, 1);
    expect(next.lengthChecks, 0);
    expect(next.reads, 0);
  });

  test('native sources stream short reads and release skipped and failed selections together', () async {
    const channel = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final reads = <int>[];
    final released = <int>[];
    final chunks = <Uint8List?>[
      Uint8List.fromList([1]),
      Uint8List.fromList([2, 3]),
      null,
    ];
    messenger.setMockMethodCallHandler(channel, (call) async {
      switch (call.method) {
        case 'selectAttachmentFiles':
          return [
            {'name': 'unknown.txt', 'source': 1},
            {'name': 'large.txt', 'source': 2, 'size': 1 << 33},
            {'name': 'missing.txt', 'source': 3, 'size': 4},
            {'name': 'other.mp4', 'source': 4, 'size': 9},
          ];
        case 'readAttachmentSource':
          final id = call.arguments[0] as int;
          reads.add(id);
          if (id == 3) throw PlatformException(code: 'attachment_read_failed');
          return chunks.removeAt(0);
        case 'releaseAttachmentSources':
          released.addAll((call.arguments as List).cast<int>());
      }
      return null;
    });
    final files = await selectAttachmentFiles(
      maxBytes: 5,
      maxCount: 4,
      formats: ['txt'],
    );
    expect(reads, [1, 1, 1, 3]);
    expect(released, [1, 2, 3, 4]);
    expect(files.first.bytes, [1, 2, 3]);
    expect(files[1].size, 1 << 33);
    expect(files.skip(1).every((file) => file.content == null), isTrue);
    await Future.wait(files.map((file) => file.clear()));
  });

  test(
    'an expired picker releases every native source without opening any',
    () async {
      const channel = MethodChannel('app.ekdys/client');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      var released = false;
      messenger.setMockMethodCallHandler(channel, (call) async {
        expect(call.method, 'releaseAttachmentSources');
        expect(call.arguments, [10, 11]);
        released = true;
        return null;
      });
      final pending = Uint8List.fromList([1, 2, 3]);
      await expectLater(
        readAttachmentSources(
          [
            {'name': 'a.txt', 'source': 10},
            {'name': 'b.txt', 'source': 11},
            {'name': 'c.txt', 'bytes': pending},
          ],
          maxBytes: null,
          maxCount: 3,
          formats: ['txt'],
          current: () => false,
        ),
        throwsFormatException,
      );
      expect(released, isTrue);
      expect(pending, [0, 0, 0]);
    },
  );

  test('a view closed while the native picker releases its sources never receives the files', () async {
    const channel = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    var active = true;
    final inline = Uint8List.fromList([7, 8, 9]);
    messenger.setMockMethodCallHandler(channel, (call) async {
      expect(call.method, 'releaseAttachmentSources');
      expect(call.arguments, [42]);
      active = false;
      return null;
    });
    await expectLater(
      readAttachmentSources(
        [
          {'name': 'note.txt', 'bytes': inline},
          {'name': 'skip.pdf', 'source': 42},
        ],
        maxBytes: null,
        maxCount: 2,
        formats: ['txt'],
        current: () => active,
      ),
      throwsA(
        isA<FormatException>().having(
          (e) => e.message,
          'message',
          'attachment_expired',
        ),
      ),
    );
    expect(inline, [0, 0, 0]);
  });

  test('attachment selections reject shared grants and ambiguous payloads before reading', () async {
    const channel = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final releases = <Object?>[];
    var reads = 0;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'readAttachmentSource') reads++;
      if (call.method == 'releaseAttachmentSources') {
        releases.add(call.arguments);
      }
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final mixed = Uint8List.fromList([2]);
    final extra = Uint8List.fromList([3]);
    for (final results in [
      [
        {'name': 'note.txt', 'source': 1},
        {'name': 'other.txt', 'source': 1},
      ],
      [
        {'name': 'note.txt', 'source': 2, 'bytes': mixed},
      ],
      [
        {'name': 'note.txt', 'source': 3, 'extra': extra},
      ],
      [
        {'name': 'note.txt', 'source': 0},
      ],
    ]) {
      await expectLater(
        readAttachmentSources(
          results,
          maxBytes: null,
          maxCount: 2,
          formats: ['txt'],
          current: () => true,
        ),
        throwsA(
          isA<FormatException>().having(
            (e) => e.message,
            'code',
            'attachment_selection_invalid',
          ),
        ),
      );
    }
    expect(reads, 0);
    expect(releases, [
      [1],
      [2],
      [3],
    ]);
    expect(mixed, [0]);
    expect(extra, [0]);
  });

  test('a native attachment block must fit the requested read', () async {
    const channel = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final releases = <Object?>[];
    var reads = 0;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'releaseAttachmentSources') {
        releases.add(call.arguments);
      } else {
        expect(call.method, 'readAttachmentSource');
        expect(call.arguments, [1, AttachmentContent.blockBytes]);
        if (++reads == 1) return Uint8List(AttachmentContent.blockBytes + 1);
      }
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    await expectLater(
      readAttachmentSources(
        [
          {'name': 'tiny.txt', 'source': 1},
        ],
        maxBytes: null,
        maxCount: 1,
        formats: ['txt'],
        current: () => true,
      ).then((files) => Future.wait(files.map((file) => file.clear()))),
      throwsFormatException,
    );
    expect(reads, 1);
    expect(releases, [
      [1],
    ]);
  });

  test(
    'attachment picker keeps the count error without exposing platform details',
    () async {
      const channel = MethodChannel('app.ekdys/client');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (call) async {
        expect(call.method, 'selectAttachmentFiles');
        throw PlatformException(
          code: 'attachment_count_exceeded',
          message: 'private path',
        );
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await expectLater(
        selectAttachmentFiles(maxBytes: null, maxCount: 1, formats: ['txt']),
        throwsA(
          isA<FormatException>().having(
            (e) => e.message,
            'code',
            'attachment_count_exceeded',
          ),
        ),
      );
    },
  );

  test('attachment reads start only while the selection still belongs to the active view', () async {
    for (final expiredBeforeLength in [true, false]) {
      final file = _SelectedFile(const Stream.empty(), name: 'note.txt');
      await expectLater(
        readAttachmentFile(
          file,
          current: () => !expiredBeforeLength && file.lengthChecks == 0,
          maxBytes: 2,
          formats: ['txt'],
        ),
        throwsA(
          isA<FormatException>().having(
            (error) => error.message,
            'message',
            'attachment_expired',
          ),
        ),
      );
      expect(file.lengthChecks, expiredBeforeLength ? 0 : 1);
      expect(file.reads, 0);
    }
  });

  test(
    'retiring a selection stops before opening or reading another chunk',
    () async {
      for (final phase in ['before', 'length', 'second chunk', 'end']) {
        var active = phase != 'before';
        var reads = 0;
        var closed = false;
        Stream<Uint8List> chunks() async* {
          try {
            reads++;
            yield Uint8List.fromList([1]);
            if (phase == 'second chunk') active = false;
            reads++;
            yield Uint8List.fromList([2]);
            if (phase == 'end') active = false;
          } finally {
            closed = true;
          }
        }

        final file = _SelectedFile(chunks());
        final bytes = await readSelectedFile(
          file,
          limit: 2,
          error: 'size',
          current: () =>
              active && (phase != 'length' || file.lengthChecks == 0),
        );
        expect(bytes, isNull);
        expect(file.lengthChecks, phase == 'before' ? 0 : 1);
        final opened = phase == 'second chunk' || phase == 'end';
        expect(file.reads, opened ? 1 : 0);
        expect(reads, opened ? 2 : 0);
        expect(closed, opened);
      }
    },
  );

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
    final content = source.takeContent()!;
    expect(content.bytes, same(original));
    await source.clear();
    expect(original, [1, 2]);
    expect(source.takeContent(), isNull);
    expect(file.reads, 1);
    await content.close();
    expect(original, [0, 0]);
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
      await selected.clear();
    } finally {
      await directory.delete(recursive: true);
    }
  });

  test('a retired editor never decodes a late background selection', () async {
    const channel = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    var current = true;
    var selections = 0;
    messenger.setMockMethodCallHandler(channel, (call) async {
      expect(call.method, 'selectLocalImage');
      selections++;
      current = false;
      // Decoding these bytes would fail if ownership were not rechecked.
      return Uint8List.fromList([1, 2]);
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    expect(await selectThemeBackground(current: () => current), isNull);
    expect(await selectThemeBackground(current: () => current), isNull);
    expect(selections, 1);
  });

  test('native profile selection preserves cancellation, rejection and the byte budget', () async {
    const channel = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final replies = <Object?>[
      null,
      PlatformException(code: 'picker_denied', message: 'private path'),
      {'bytes': Uint8List(2)},
      PlatformException(code: 'server_profile_invalid'),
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
    Future<Uint8List?> pick() =>
        pickServerProfileFile(limit: 2, current: () => true);
    expect(await pick(), isNull);
    await expectLater(pick(), throwsA(isA<SelectionFailure>()));
    await expectLater(pick(), throwsA(isA<SelectionFailure>()));
    await expectLater(
      pick(),
      throwsA(
        isA<FormatException>().having(
          (e) => e.message,
          'code',
          'server_profile_invalid',
        ),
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
