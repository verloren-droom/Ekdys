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
      final reader = FrameReader(Stream.value(Uint8List(24)));
      var builds = 0;
      await for (final _ in previewPackages(reader)) {
        builds++;
        await reader.close();
      }
      expect(builds, 1);
    },
  );

  test('preview accepts split frames and reports a failed build separately from EOF', () async {
    final header = ByteData(12)
      ..setUint32(0, 1)
      ..setUint32(4, 2)
      ..setUint32(8, 1);
    final bytes = [
      ...header.buffer.asUint8List(),
      1,
      2,
      3,
      4,
      ...Uint8List(12),
    ];
    final frames = await previewPackages(
      FrameReader(Stream.fromIterable(bytes.map((byte) => [byte]))),
    ).toList();
    expect(frames.length, 2);
    expect(frames.first!.manifest, [1]);
    expect(frames.first!.source, [2, 3]);
    expect(frames.first!.resources, [4]);
    expect(frames.last, isNull);
    for (final partial in [
      bytes.take(11).toList(),
      bytes.take(15).toList(),
      List.filled(12, 255),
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
      final data = Uint8List(12 + 1 + size + 1 + 12);
      ByteData.sublistView(data)
        ..setUint32(0, 1)
        ..setUint32(4, size)
        ..setUint32(8, 1);
      data[12] = 1;
      data[13 + size - 1] = 2;
      data[13 + size] = 3;
      final frames = await previewPackages(FrameReader(Stream.value(data)))
          .toList();
      expect(frames.length, 2);
      expect(frames.first!.manifest.single, 1);
      expect(frames.first!.source.length, size);
      expect(frames.first!.source.last, 2);
      expect(frames.first!.resources.single, 3);
      expect(frames.last, isNull);
    },
  );

  testWidgets(
    'a build error and a redraw keep focus, caret and text for the same input',
    (tester) async {
      final bridge = ClientBridge()..status = BridgeStatus.active;
      final builds = ValueNotifier<({PreviewPackage? package})?>(null);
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
          package: (
            manifest: Uint8List(1),
            source: Uint8List(1),
            resources: Uint8List(0),
          ),
        );
        await tester.pumpAndSettle();
      }

      await show('Add', 'comment');
      final field = find.byType(EditableText);
      await tester.tap(field);
      await tester.enterText(field, 'draft');
      final editor = tester.widget<EditableText>(field);
      editor.controller.selection = const TextSelection.collapsed(offset: 2);
      builds.value = (package: null);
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
