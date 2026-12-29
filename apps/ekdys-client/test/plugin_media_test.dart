import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/bridge/plugin_view.dart';
import 'package:ekdys_client/local_media.dart';
import 'package:ekdys_client/media_source.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/transfer_page.dart';
import 'package:ekdys_client/widgets/workspace/plugin_media_preview.dart';
import 'package:ekdys_client/widgets/workspace/plugin_workspace.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

const _media = {'resource': 'intro.mp4', 'bytes': transferPageBytes + 2};

Map<String, dynamic> _view(Object? media) => {
  'revision': 1,
  'view': <String, dynamic>{'text': '', 'actions': [], 'media': media},
};

final class _Runtime extends CliConnection {
  _Runtime() : super(preview: true) {
    status = RuntimeStatus.ready;
  }
  int widget = 0;
  final reads = <Map<String, dynamic>>[];
  Completer<void>? gate;
  Map<String, dynamic>? reply;
  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    if (operation == 'close') {
      return {'sequence': widget + 1, 'status': 'ready'};
    }
    expect(operation, 'preview');
    widget++;
    return {
      'sequence': widget,
      'status': 'view',
      'widgetId': widget,
      'plugin': 'dev.example.widget',
      'resumed': widget > 1,
      'lifetimeSeconds': 60,
      ..._view(_media),
    };
  }

  @override
  Future<Map<String, dynamic>?> readMedia(
    Map<String, dynamic> fields,
    bool Function() wanted,
  ) async {
    expect(wanted(), isTrue);
    reads.add(fields);
    await gate?.future;
    if (!wanted()) return null;
    return reply ??
        {
          'sequence': reads.length + widget,
          'widgetId': widget,
          'revision': 1,
          if (fields['range'] case {'length': final int count}) ...{
            'status': 'media_data',
            'value': base64Encode(Uint8List(count)),
          } else ...{
            'status': 'media_info',
            'audio': false,
            'width': 128,
            'height': 72,
          },
        };
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('a player selects one host-sized resource in an ordinary view', () {
    expect(
      PluginView.parse(_view(_media)).media?.format,
      LocalMediaFormat.video,
    );
    for (final invalid in [
      null,
      {'resource': 'intro.mp4'},
      {..._media, 'bytes': 0},
      {..._media, 'bytes': 9007199254740992},
      {..._media, 'bytes': 1.0},
      {..._media, 'path': 'private'},
      for (final name in [
        'mp4',
        'a..mp4',
        'Intro.mp4',
        '/a.mp4',
        'web.webm',
        'x.M4A',
        'a' * 61 + '.mp4',
      ])
        {..._media, 'resource': name},
    ]) {
      expect(() => PluginView.parse(_view(invalid)), throwsFormatException);
    }
    for (final invalid in ['layout', 'page', 'dialog']) {
      final input = _view(_media);
      input['view'][invalid] = 'conversation';
      expect(() => PluginView.parse(input), throwsFormatException);
    }
  });

  test(
    'one cursor serializes concurrent reads and erases retired blocks',
    () async {
      final blocks = <Uint8List>[];
      final source = BlockMediaSource(
        size: 6,
        blockSize: 4,
        current: () => true,
        load: (offset, length) async {
          final bytes = Uint8List.fromList(
            List.generate(length, (i) => offset + i + 1),
          );
          blocks.add(bytes);
          return bytes;
        },
      );
      final results = await Future.wait([
        source.readAt(0, 2),
        source.readAt(1, 12),
        source.readAt(4, 12),
      ]);
      expect(results, [
        [1, 2],
        [2, 3, 4],
        [5, 6],
      ]);
      expect(blocks, [
        [0, 0, 0, 0],
        [5, 6],
      ]);
      results.last[0] = 0;
      expect(await source.readAt(4, 2), [5, 6]);
      source.discard();
      expect(blocks.last, [0, 0]);
      expect(await source.readAt(5, 1), [6]);
      await source.close();
      expect(blocks.last, [0, 0]);
      await expectLater(source.readAt(0, 1), throwsFormatException);
    },
  );

  test(
    'discard rejects pending and queued reads without poisoning a new seek',
    () async {
      final late = Completer<Uint8List>();
      var requests = 0;
      final source = BlockMediaSource(
        size: 6,
        blockSize: 3,
        current: () => true,
        load: (offset, length) async {
          requests++;
          return requests == 1 ? late.future : Uint8List(length);
        },
      );
      final first = expectLater(source.readAt(0, 1), throwsFormatException);
      final second = expectLater(source.readAt(3, 2), throwsFormatException);
      source.discard();
      final fresh = source.readAt(4, 1);
      final bytes = Uint8List.fromList([1, 2, 3]);
      late.complete(bytes);
      await Future.wait([first, second]);
      expect(await fresh, [0]);
      expect(bytes, everyElement(0));
      expect(requests, 2);
      await source.close();
    },
  );

  late ClientBridge bridge;
  late _Runtime runtime;
  Future<void> mount() =>
      bridge.preview(PluginFiles(Uint8List(1), Uint8List(1)), locale: 'en');
  setUp(() {
    runtime = _Runtime();
    bridge = ClientBridge(connection: runtime);
    addTearDown(bridge.dispose);
  });

  test('media reads do not notify UI or cross a resumed build with the same revision', () async {
    await mount();
    final view = bridge.view!;
    final opening = bridge.openMedia(view);
    final source = opening.source;
    final media = await opening.info;
    expect(media.content, same(source));
    expect(media.aspectRatio, 16 / 9);
    expect(media.hasAudio, isFalse);
    var changes = 0;
    bridge.addListener(() => changes++);
    expect(await source.readAt(transferPageBytes + 1, 4), [0]);
    expect(await source.readAt(transferPageBytes, 2), [0, 0]);
    expect(runtime.reads, [
      {'widgetId': 1, 'revision': 1},
      {
        'widgetId': 1,
        'revision': 1,
        'range': {'offset': transferPageBytes, 'length': 2},
      },
    ]);
    expect(bridge.busy, isFalse);
    expect(changes, 0);
    runtime.gate = Completer();
    final pending = expectLater(
      source.readAt(1, 1),
      throwsA(isA<CliOperationError>()),
    );
    await mount();
    runtime.gate!.complete();
    await pending;
    expect(source.isOpen, isFalse);
    expect(() => bridge.openMedia(view), throwsA(isA<CliOperationError>()));
    await expectLater(
      source.readAt(transferPageBytes, 2),
      throwsFormatException,
    );
    await source.close();
  });

  test('rejects stale, malformed, short and refused replies and preserves the original code', () async {
    await mount();
    final opening = bridge.openMedia(bridge.view!);
    final source = (await opening.info).content;
    final reply = {
      'sequence': 2,
      'status': 'media_data',
      'widgetId': 1,
      'revision': 1,
      'value': 'AQI=',
    };
    for (final invalid in [
      {...reply, 'revision': 2},
      {...reply, 'widgetId': 2},
      {...reply, 'value': 'AQ=='},
      {...reply, 'value': 'AQJ='},
      {...reply, 'unexpected': true},
    ]) {
      runtime.reply = invalid;
      await expectLater(
        source.readAt(transferPageBytes, 2),
        throwsFormatException,
      );
    }
    runtime.reply = {
      'sequence': 3,
      'status': 'rejected',
      'code': 'gui_permission_expired',
    };
    await expectLater(
      source.readAt(transferPageBytes, 2),
      throwsA(
        isA<CliOperationError>().having(
          (e) => e.code,
          'code',
          'gui_permission_expired',
        ),
      ),
    );
    expect(source.isOpen, isFalse);
    expect(bridge.status, BridgeStatus.failed);
    expect(bridge.error, 'gui_permission_expired');
    runtime.reply = reply;
    await expectLater(
      source.readAt(transferPageBytes, 2),
      throwsFormatException,
    );
    await opening.source.close();
  });

  testWidgets(
    'rendering a widget is lazy and collapse cancels an in-flight open',
    (tester) async {
      await mount();
      final strings = ClientStrings.resolve(const Locale('en'));
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PluginWorkspace(bridge: bridge, strings: strings),
          ),
        ),
      );
      expect(runtime.reads, isEmpty);
      final tile = find.text('intro.mp4');
      expect(tile, findsOneWidget);
      runtime.gate = Completer();
      await tester.tap(tile);
      await tester.pump();
      expect(runtime.reads, hasLength(1));
      expect(find.byType(PluginMediaPreview), findsOneWidget);
      await tester.tap(tile);
      runtime.gate!.complete();
      await tester.pumpAndSettle();
      expect(find.byType(PluginMediaPreview), findsNothing);
      expect(tester.takeException(), isNull);
      runtime.reply = {
        'sequence': 3,
        'status': 'rejected',
        'code': 'media_unsupported',
      };
      await tester.tap(tile);
      await tester.pumpAndSettle();
      expect(find.text(strings.attachmentPreviewUnsupported), findsOneWidget);
      expect(runtime.reads, hasLength(2));
      await tester.pumpWidget(const SizedBox());
      await bridge.stop();
    },
  );
}
