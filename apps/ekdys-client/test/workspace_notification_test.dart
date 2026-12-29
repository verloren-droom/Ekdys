import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/account/account_capability.dart';
import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/device_access.dart';
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/server_connection.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const account = MethodChannel('app.ekdys/account');
  const device = MethodChannel('app.ekdys/device');
  const request = '1234567890abcdef1234567890abcdef';
  final plugin = InstalledPlugin(
    'dev.test.chat',
    '0.1.1',
    'a' * 64,
    true,
    serverConnection: true,
  );

  const backgroundGrant = 'client.background.run';
  const posted = ['sync', 'available', 'authorize', 'ready', 'perform', 'ok'];
  // Change lifecycle while a different step owns the outstanding reply.
  for (final (boundary, expected) in <(String, List<String>)>[
    ('before sync', []),
    ('waiting for automation', posted),
    ('cancel while waiting', []),
    ('neither', []),
    ('notifications only', []),
    ('background only', ['sync']),
    ('both', posted),
    ('foreground notifications', posted),
    ('foreground neither', ['sync']),
    ('no tray adapter', []),
    ('no lease', []),
    ('foreground lease', []),
    ('lost lease', ['sync']),
    ('hide while authorizing', posted),
    ('hide while posting', posted),
    ('sync', ['sync']),
    ('available', ['sync', 'available', 'cancelled']),
    ('authorize', ['sync', 'available', 'authorize', 'cancelled']),
    ('ready', ['sync', 'available', 'authorize', 'ready', 'cancelled']),
    (
      'perform',
      ['sync', 'available', 'authorize', 'ready', 'perform', 'unknown'],
    ),
  ]) {
    test('workspace notification policy at $boundary', () async {
      final foreground =
          boundary == 'foreground notifications' ||
          boundary == 'foreground neither';
      final background = !{
        'neither',
        'notifications only',
        'foreground notifications',
        'foreground neither',
      }.contains(boundary);
      final notifications = !{
        'neither',
        'background only',
        'foreground neither',
      }.contains(boundary);
      final runtime = TestServerRuntime(pluginDirectory: '/fixture/plugins')
        ..passwordOnly = true
        ..capabilities = {'widget.echo', 'plugin.approvals'};
      final connection = AccountConnection(
        capabilities: {
          ...testAccountCapabilities,
          if (boundary != 'no tray adapter') AccountCapability.traySync,
        },
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      final bridge = ClientBridge(connection: runtime)
        ..account = connection
        ..notificationLabels = () => ['Title', 'Activity'];
      addTearDown(() {
        connection.dispose();
        bridge.dispose();
        messenger.setMockMethodCallHandler(account, null);
        messenger.setMockMethodCallHandler(device, null);
      });
      final steps = <String>[];
      var current = boundary != 'before sync';
      void step(String name) {
        steps.add(name);
        if (boundary == name) current = false;
      }

      var sequence = 0;
      final releaseRead = Completer<void>();
      Map<String, Object> view({bool notify = false}) => {
        'text': 'Conversation',
        'layout': 'conversation',
        'syncAction': 'sync',
        'navigation': {
          'id': 'select',
          'label': 'Chats',
          'emptyText': 'Empty',
          'selected': null,
          'items': [],
        },
        'actions': [
          if (notify)
            {'id': 'alert', 'label': 'Notify', 'device': notificationOperation},
        ],
        if (notify) 'notificationAction': 'alert',
      };

      messenger.setMockMethodCallHandler(account, (call) async {
        if (call.method == 'signIn') {
          return {
            'id': 'user:$request',
            'traffic': {'uploaded': 1, 'downloaded': 1, 'elapsedMicros': 1},
          };
        }
        if (call.method == 'cancel') return null;
        if (call.method == 'announcement') {
          await releaseRead.future;
          return {'active': false, 'notice': null};
        }
        final command = call.arguments['request'] as Map;
        if (command['operation'] == 'presence') return null;
        final base = {'sequence': ++sequence, 'widgetId': 1};
        final connection = {
          if (boundary != 'no lease')
            'pluginConnection': boundary == 'lost lease' && sequence > 1
                ? {'reason': 'denied'}
                : {
                    'traffic': null,
                    'background': background && boundary != 'foreground lease',
                  },
        };
        if (command['operation'] == 'open') {
          return jsonEncode({
            ...base,
            ...connection,
            'plugin': plugin.name,
            'status': 'view',
            'revision': 1,
            'view': view(),
            'remembered': true,
            'lifetimeSeconds': 1800,
            'granted': [
              'client.account.invoke',
              if (background) backgroundGrant,
              if (notifications) notificationOperation,
            ],
          });
        }
        expectSync(command['background'], foreground ? isNull : isTrue);
        if (command['action'] == 'sync') {
          step('sync');
          return jsonEncode({
            ...base,
            'status': 'view',
            'revision': 2,
            ...connection,
            'view': view(notify: true),
          });
        }
        expectSync(command['action'], 'alert');
        final status = command['device']?['result']['status'] as String?;
        if (status == null || status == 'authorized') {
          if (status != null) step('ready');
          return jsonEncode({
            ...base,
            'revision': 2,
            'status': status == null ? 'device_request' : 'device_ready',
            'request': request,
            'timeoutMs': 1000,
            if (status == null) 'capability': notificationOperation,
          });
        }
        step(status);
        return jsonEncode({
          ...base,
          'status': 'view',
          'revision': 3,
          ...connection,
          'view': view(),
        });
      });
      messenger.setMockMethodCallHandler(device, (call) async {
        step(call.method);
        if (call.method == 'available') return true;
        if ((call.method == 'authorize' &&
                boundary == 'hide while authorizing') ||
            (call.method == 'perform' && boundary == 'hide while posting')) {
          bridge.cancelDevice(foregroundOnly: true);
        }
        expectSync(call.arguments['passive'], true);
        return {'status': call.method == 'authorize' ? 'authorized' : 'ok'};
      });
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await connection.signIn({}), isTrue);
      await bridge.enable(plugin);
      expect(bridge.canSync, isTrue, reason: bridge.error);
      final eligible =
          background &&
          !{
            'no tray adapter',
            'no lease',
            'foreground lease',
          }.contains(boundary);
      expect(bridge.canSyncInTray, eligible);
      var accountUpdates = 0;
      connection.addListener(() => accountUpdates++);
      final waiting =
          boundary == 'waiting for automation' ||
          boundary == 'cancel while waiting';
      final read = waiting
          ? connection.readAnnouncement(showing: null, ack: null)
          : null;
      final sync = bridge.syncWorkspace(
        background: !foreground,
        currentRound: () => current,
      );
      if (read != null) {
        expect(steps, isEmpty);
        if (boundary == 'cancel while waiting') current = false;
        releaseRead.complete();
        await read;
      }
      await sync;
      expect(bridge.canSyncInTray, eligible && boundary != 'lost lease');
      expect(steps, expected);
      expect(
        accountUpdates,
        0,
        reason: 'Automatic reads must not toggle the entire account UI',
      );
      expect(bridge.error, isNull);
      expect(bridge.status, BridgeStatus.active);
      expect(bridge.busy, isFalse);
      await connection.close();
    });
  }
}
