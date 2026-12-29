import 'dart:typed_data';
import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../../../apps/ekdys-client/test/support/keyboard.dart';
import '../../../apps/ekdys-client/test/support/server_connection.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const cli = String.fromEnvironment('EKDYS_TEST_CLI');
  const chat = String.fromEnvironment('EKDYS_TEST_CHAT_PACKAGE');
  const skip = cli == '' || chat == '';

  test(
    'admin preview keeps local changes only for the current chat session',
    () async {
      final server = Directory(chat).parent.uri.resolve('server/');
      final manifest = jsonDecode(
        await File.fromUri(server.resolve('plugin.json')).readAsString(),
      ) as Map;
      manifest['permissions'] = [];
      manifest['contributions'] = [
        {'type': 'ui.administration'},
      ];
      final source = await File.fromUri(server.resolve('plugin.js'))
          .readAsBytes();
      final resources = BytesBuilder(copy: false);
      for (var part = 0; ; part++) {
        final file = File.fromUri(server.resolve('resources-$part.bin'));
        if (!await file.exists()) break;
        resources.add(await file.readAsBytes());
      }
      final bytes = resources.takeBytes();
      PluginFiles package() => PluginFiles(
        utf8.encode(jsonEncode(manifest)),
        source,
        payload: bytes.isEmpty ? null : PluginPayload.bytes(bytes),
      );
      Future<ClientBridge> openPreview() async {
        final runtime = CliConnection(preview: true);
        final bridge = ClientBridge(connection: runtime);
        addTearDown(() async {
          await bridge.close();
          bridge.dispose();
        });
        await runtime.connect(cli);
        expect(runtime.capabilities, {'widget.echo', 'widget.preview'});
        await bridge.preview(package(), locale: 'en');
        expect(bridge.error, isNull);
        return bridge;
      }

      final bridge = await openPreview();
      final initial = bridge.administration!;
      expect(initial.description['title'], 'Chat administration');
      Future<Map<String, Object?>> command(String operation, [String? value]) =>
          bridge.previewCommand(bridge.administration!.id, {
            'operation': operation,
            'value': ?value,
          });
      final accounts = (await command('account_list'))['entries'] as List;
      final user = accounts.first as String;
      await command('mute', user);
      await command('word_add', 'sample');
      await command('retract_window', '60');
      await command('set_max_count', '3');
      final other = await openPreview();
      final otherId = other.administration!.id;
      Future<List> otherTerms() async =>
          (await other.previewCommand(otherId, {
                'operation': 'term_list',
              }))['entries']
              as List;
      expect(await otherTerms(), isEmpty);
      await other.previewCommand(otherId, {
        'operation': 'word_add',
        'value': 'separate',
      });
      await bridge.preview(package(), locale: 'zh');
      expect(bridge.administration!.description['title'], '聊天管理');
      await expectLater(
        bridge.previewCommand(initial.id, {'operation': 'account_list'}),
        throwsA(isA<CliOperationError>()),
      );
      expect((await command('mute_states'))['active'], [user]);
      expect((await command('term_list'))['entries'], ['sample']);
      expect((await command('window_status'))['retractMinutes'], 60);
      expect((await command('attachment_rules'))['maxCount'], 3);
      await command('unmute', user);
      expect((await command('mute_states'))['active'], isEmpty);
      await bridge.resetPreview(locale: 'zh');
      expect((await command('term_list'))['entries'], isEmpty);
      expect((await command('window_status'))['retractMinutes'], 5);
      await bridge.stop();
      expect(bridge.administration, isNull);
      expect(await otherTerms(), ['separate']);
      await bridge.preview(package(), locale: 'en');
      expect((await command('term_list'))['entries'], isEmpty);
    },
    skip: skip,
  );

  testWidgets(
    'chat keeps its navigation entry when required permission is denied',
    (tester) async {
      mockKeyboardPresence(false);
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
          await bridge.library.installSelection(
            await bridge.library.selectPackage(const PluginPath(chat)),
            null,
          );
          await bridge.enable(bridge.library.items.single);
          expect(bridge.permissions.map((p) => (p.capability, p.required)), [
            ('client.account.invoke', true),
            ('client.background.run', false),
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

          // Keep real pipe I/O on the live clock while the test advances the
          // widget clock through desktop and compact navigation layouts.
          final logo = bridge.library.logo(bridge.library.items.single)!;
          final loaded = Completer<void>();
          void observe() {
            if (logo.value != null && !loaded.isCompleted) loaded.complete();
          }

          logo.addListener(observe);
          addTearDown(() => logo.removeListener(observe));
          await loaded.future.timeout(const Duration(seconds: 5));
        });
        for (final width in [1100.0, 325.0]) {
          tester.view.physicalSize = Size(width, 700);
          await tester.pumpAndSettle();
          expect(navigation.hitTestable(), findsOneWidget);
          final logo = bridge.library.logo(bridge.library.items.single)!;
          expect(find.image(MemoryImage(logo.value!)), findsWidgets);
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
    skip: skip,
  );
}
