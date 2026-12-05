import 'dart:io';

import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/strings.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../../../apps/ekdys-client/test/support/keyboard.dart';
import '../../../apps/ekdys-client/test/support/server_connection.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(loadClientLanguages);

  testWidgets(
    'chat keeps its navigation entry when required permission is denied',
    (tester) async {
      mockKeyboardPresence(false);
      const cli = String.fromEnvironment('EKDYS_TEST_CLI'),
          chat = String.fromEnvironment('EKDYS_TEST_CHAT_PACKAGE');
      const id = 'dev.ekdys.chat-ts';
      final navigation = find.byKey(const ValueKey('navigation-$id'));
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final directory = Directory.systemTemp.createTempSync('ekdys-test-chat-');
      final bridge = ClientBridge(
        connection: CliConnection(pluginDirectory: directory.path),
      );
      try {
        await tester.pumpWidget(
          EkdysClient(bridge: bridge, accountStorage: TestServerPreferences()),
        );
        await tester.runAsync(() async {
          await bridge.start(cli);
          final runtimePid = bridge.runtime.processId;
          await bridge.library.installLocal(chat, null);
          await bridge.enable(bridge.library.items.single);
          expect(bridge.permissions.map((p) => (p.capability, p.required)), [
            ('client.account.invoke', true),
            ('client.notification.show', false),
          ]);
          expect(
            await bridge.consent(bridge.pendingConsent!, [
              'client.notification.show',
            ]),
            isFalse,
          );
          expect(bridge.view, isNull);
          expect(bridge.error, 'gui_required_permission_missing');
          expect(bridge.runtime.status, RuntimeStatus.ready);
          expect(bridge.runtime.processId, runtimePid);
        });
        for (final width in [1100.0, 325.0]) {
          tester.view.physicalSize = Size(width, 700);
          await tester.pumpAndSettle();
          expect(navigation.hitTestable(), findsOneWidget);
          await tester.tap(navigation);
          await tester.pumpAndSettle();
          expect(
            find.byKey(const ValueKey('workspace-disabled-$id')),
            findsOneWidget,
          );
          expect(bridge.view, isNull);
          await tester.tap(find.byKey(const ValueKey('workspace-enable-$id')));
          await tester.pumpAndSettle();
          final toggle = find.byKey(const ValueKey('plugin-switch-$id'));
          expect(toggle.hitTestable(), findsOneWidget);
          expect(tester.widget<Switch>(toggle).value, isFalse);
          expect(bridge.pendingConsent, isNull);
        }
        await tester.runAsync(() async {
          await bridge.enable(bridge.library.items.single);
          expect(
            await bridge.consent(bridge.pendingConsent!, [
              'client.account.invoke',
            ]),
            isTrue,
          );
        });
        for (final width in [1100.0, 325.0]) {
          tester.view.physicalSize = Size(width, 700);
          await tester.pumpAndSettle();
          await tester.tap(navigation);
          await tester.pumpAndSettle();
          expect(
            tester
                .widget<IconButton>(
                  find.byKey(const ValueKey('plugin-toolbar-menu')),
                )
                .onPressed,
            isNull,
          );
          expect(bridge.view!.actions, isEmpty);
          expect(find.byKey(const ValueKey('plugin-dialog')), findsNothing);
        }
      } finally {
        await tester.runAsync(bridge.close);
        await tester.pumpWidget(const SizedBox.shrink());
        directory.deleteSync(recursive: true);
      }
    },
    skip:
        const String.fromEnvironment('EKDYS_TEST_CLI') == '' ||
        const String.fromEnvironment('EKDYS_TEST_CHAT_PACKAGE') == '',
  );
}
