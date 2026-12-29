import 'dart:typed_data';

import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/preview_session.dart';
import 'package:ekdys_client/cli_frames.dart';
import 'package:ekdys_client/bridge/plugin_view.dart';
import 'package:ekdys_client/preview.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test(
    'retiring a preview discards coalesced builds still in the input buffer',
    () async {
      final reader = FrameReader(Stream.value(Uint8List(32)));
      var builds = 0;
      await for (final _ in previewPackages(reader)) {
        builds++;
        await reader.close();
      }
      expect(builds, 1);
    },
  );

  test(
    'large preview headers never allocate the advertised resource size',
    () async {
      const size = (1 << 32) + 37;
      final header = ByteData(16)
        ..setUint32(0, 1)
        ..setUint32(4, 1)
        ..setUint64(8, size);
      final reader = FrameReader(
        Stream.value([...header.buffer.asUint8List(), 1, 2, 3]),
      );
      addTearDown(reader.close);
      final first = await previewPackages(reader).first;
      final payload = first!.payload!;
      expect(payload.remaining, size);
      expect(await payload.read(1), [3]);
      expect(payload.remaining, size - 1);
      await expectLater(payload.read(1), throwsFormatException);
    },
  );

  test('skipping a rejected body preserves the next preview header', () async {
    final header = ByteData(16)
      ..setUint32(0, 1)
      ..setUint32(4, 1)
      ..setUint64(8, 4);
    final reader = FrameReader(
      Stream.value([
        ...header.buffer.asUint8List(),
        1,
        2,
        3,
        4,
        5,
        6,
        ...Uint8List(16),
      ]),
    );
    addTearDown(reader.close);
    final builds = await previewPackages(reader).toList();
    expect(builds.first!.payload!.remaining, 0);
    expect(builds.last, isNull);
  });

  test('preview accepts split frames and reports a failed build separately from EOF', () async {
    final header = ByteData(16)
      ..setUint32(0, 1)
      ..setUint32(4, 2)
      ..setUint64(8, 1);
    final bytes = [
      ...header.buffer.asUint8List(),
      1,
      2,
      3,
      4,
      ...Uint8List(16),
    ];
    final frames =
        await previewPackages(
          FrameReader(Stream.fromIterable(bytes.map((byte) => [byte]))),
        ).asyncMap((package) async {
          if (package != null) expect(await package.payload!.read(1), [4]);
          return package;
        }).toList();
    expect(frames.length, 2);
    expect(frames.first!.manifest, [1]);
    expect(frames.first!.source, [2, 3]);
    expect(frames.first!.payload!.remaining, 0);
    expect(frames.last, isNull);
    for (final partial in [
      bytes.take(11).toList(),
      bytes.take(19).toList(),
      List.filled(16, 255),
    ]) {
      await expectLater(
        previewPackages(FrameReader(Stream.value(partial))).drain<void>(),
        throwsFormatException,
      );
    }
  });

  test(
    'a single pipe read can contain a large plugin and the next header',
    () async {
      const size = 64 * 1024;
      final data = Uint8List(16 + 1 + size + 1 + 16);
      ByteData.sublistView(data)
        ..setUint32(0, 1)
        ..setUint32(4, size)
        ..setUint64(8, 1);
      data[16] = 1;
      data[17 + size - 1] = 2;
      data[17 + size] = 3;
      final frames = await previewPackages(FrameReader(Stream.value(data)))
          .asyncMap((package) async {
            if (package != null) expect(await package.payload!.read(1), [3]);
            return package;
          })
          .toList();
      expect(frames.length, 2);
      expect(frames.first!.manifest.single, 1);
      expect(frames.first!.source.length, size);
      expect(frames.first!.source.last, 2);
      expect(frames.first!.payload!.remaining, 0);
      expect(frames.last, isNull);
    },
  );

  testWidgets(
    'a build error and a redraw keep focus, caret and text for the same input',
    (tester) async {
      final bridge = ClientBridge()..status = BridgeStatus.active;
      final builds = ValueNotifier<({int revision, bool built})?>(null);
      addTearDown(bridge.dispose);
      addTearDown(builds.dispose);
      await tester.pumpWidget(PluginPreview(bridge, builds));
      expect(find.byType(CircularProgressIndicator), findsOneWidget);

      Future<void> show(String label, String input) async {
        bridge.view = PluginView.parse({
          'revision': 1,
          'view': {
            'text': 'Count: 1',
            'actions': [
              {'id': 'increment', 'label': label},
            ],
            'input': {'id': input, 'label': 'Comment', 'maxBytes': 100},
          },
        });
        builds.value = (
          revision: (builds.value?.revision ?? 0) + 1,
          built: true,
        );
        await tester.pumpAndSettle();
      }

      await show('Add', 'comment');
      final field = find.byType(EditableText);
      await tester.tap(field);
      await tester.enterText(field, 'draft');
      final editor = tester.widget<EditableText>(field);
      editor.controller.selection = const TextSelection.collapsed(offset: 2);
      builds.value = (revision: 2, built: false);
      await tester.pumpAndSettle();
      expect(find.text('Add'), findsOneWidget);
      expect(find.text('draft'), findsOneWidget);
      await show('Add another', 'comment');
      expect(find.text('Add another'), findsOneWidget);
      final current = tester.widget<EditableText>(field);
      expect(current.focusNode.hasFocus, isTrue);
      expect(current.controller.selection.baseOffset, 2);
      expect(current.controller.text, 'draft');
      await show('Add another', 'different');
      expect(find.text('draft'), findsNothing);
      await tester.pumpWidget(const SizedBox());
    },
  );
}
