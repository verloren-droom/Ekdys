import 'dart:async';
import 'dart:ui' show FrameTiming;

import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:ekdys_client/widgets/navigation/client_navigation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

class _WindowBridge extends ClientBridge {
  _WindowBridge() {
    runtime.capabilities = {'plugin.library'};
    library.items = [
      InstalledPlugin(
        'dev.test.window',
        '0.1.1',
        'a' * 64,
        true,
        navigationLabel: 'Window',
      ),
    ];
  }

  Completer<bool>? separating;
  int separations = 0;

  @override
  bool isActive(InstalledPlugin target) => separating != null;

  @override
  Future<bool> separate() {
    separations++;
    return separating!.future;
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const window = MethodChannel('app.ekdys/workspace-window');
  const desktop = MethodChannel('app.ekdys/desktop');
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  late _WindowBridge bridge;
  late Completer<int?> opened;
  late Completer<void> closed;
  late List<String> events;

  Future<VoidCallback> detach(
    WidgetTester tester, {
    Completer<bool>? separating,
    int? viewId,
  }) async {
    bridge = _WindowBridge();
    bridge.separating = separating;
    opened = Completer<int?>();
    if (viewId != null) opened.complete(viewId);
    closed = Completer<void>();
    events = [];
    messenger.setMockMethodCallHandler(desktop, (call) async {
      if (call.method == 'configure') return true;
      if (call.method == 'quit') events.add('quit');
      return null;
    });
    messenger.setMockMethodCallHandler(window, (call) async {
      switch (call.method) {
        case 'supported':
          return true;
        case 'open':
          events.add('open');
          return opened.future;
        case 'close':
          events.add('close ${call.arguments}');
          await closed.future;
          events.add('closed');
          return null;
        default:
          fail('Unexpected window request ${call.method}');
      }
    });
    addTearDown(() {
      messenger.setMockMethodCallHandler(desktop, null);
      messenger.setMockMethodCallHandler(window, null);
    });
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final navigation = tester.widget<ClientNavigation>(
      find.byType(ClientNavigation),
    );
    void open() => navigation.onDetach!(navigation.pluginEntries.single);
    open();
    await tester.idle();
    return open;
  }

  Future<void> quit() => messenger.handlePlatformMessage(
    desktop.name,
    desktop.codec.encodeMethodCall(const MethodCall('action', 'quit')),
    (data) => desktop.codec.decodeEnvelope(data!),
  );

  for (final failed in [false, true]) {
    testWidgets('quit retires pending separation (error $failed)', (
      tester,
    ) async {
      final separation = Completer<bool>();
      final open = await detach(tester, separating: separation);
      expect(bridge.separations, 1);
      final quitting = quit();
      await tester.idle();
      open();
      final beforeReply = events.toList();
      if (failed) {
        separation.completeError(StateError('retired'));
      } else {
        separation.complete(true);
      }
      await tester.pumpAndSettle();
      expect(beforeReply, isEmpty);
      expect(events, ['quit']);
      expect(bridge.separations, 1);
      expect(find.byType(AlertDialog), findsNothing);
      await quitting;
      await tester.pumpWidget(const SizedBox.shrink());
    });
  }

  testWidgets('quit waits for a late native view to be returned', (
    tester,
  ) async {
    final open = await detach(tester);
    expect(events, ['open']);
    final quitting = quit();
    await tester.idle();
    open();
    opened.complete(47);
    await tester.pumpAndSettle();
    expect(events, ['open', 'close 47']);
    closed.complete();
    await quitting;
    await tester.pumpWidget(const SizedBox.shrink());
    expect(events, ['open', 'close 47', 'closed', 'quit']);
  });

  testWidgets('a failed open during quit does not present a dialog', (
    tester,
  ) async {
    await detach(tester);
    final quitting = quit();
    await tester.idle();
    opened.completeError(PlatformException(code: 'closed'));
    await tester.pumpAndSettle();
    await quitting;
    expect(events, ['open', 'quit']);
    expect(find.byType(AlertDialog), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('quit joins a system close through the last rasterized frame', (
    tester,
  ) async {
    final id = tester.view.viewId;
    await detach(tester, viewId: id);
    final removing = messenger.handlePlatformMessage(
      window.name,
      window.codec.encodeMethodCall(MethodCall('detach', id)),
      (data) {
        window.codec.decodeEnvelope(data!);
        events.add('frame retired');
      },
    );
    await tester.pump();
    expect(events, ['open', 'close $id']);
    final quitting = quit();
    await tester.idle();
    expect(events, ['open', 'close $id']);
    tester.platformDispatcher.onReportTimings!([
      FrameTiming(
        vsyncStart: 0,
        buildStart: 0,
        buildFinish: 0,
        rasterStart: 0,
        rasterFinish: 0,
        rasterFinishWallTime: 0,
        frameNumber: tester.platformDispatcher.frameData.frameNumber,
      ),
    ]);
    await removing;
    expect(events, ['open', 'close $id', 'frame retired']);
    closed.complete();
    await quitting;
    await tester.pumpWidget(const SizedBox.shrink());
    expect(events, ['open', 'close $id', 'frame retired', 'closed', 'quit']);
  });

  for (final removed in [false, true]) {
    testWidgets('quit joins exactly one window close (removed $removed)', (
      tester,
    ) async {
      // Hand a real view to the state, then retire it before rendering a
      // frame. Widget tests expose only the implicit engine view.
      final id = tester.view.viewId;
      await detach(tester, viewId: id);
      expect(events, ['open']);
      if (removed) await bridge.runtime.close();
      final quitting = quit();
      await tester.idle();
      expect(events, ['open', 'close $id']);
      closed.complete();
      await quitting;
      await tester.pumpWidget(const SizedBox.shrink());
      expect(events, ['open', 'close $id', 'closed', 'quit']);
    });
  }
}
