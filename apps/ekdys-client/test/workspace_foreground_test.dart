import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/plugins/plugin_manager_panel.dart';
import 'package:ekdys_client/workspace_owners.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/server_connection.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const channel = MethodChannel('app.ekdys/account');
  late AccountConnection account;
  late WorkspaceOwners owners;
  late ClientBridge main;
  late List<String> operations;
  late Map<String, Completer<void>> gates;
  late bool failRelease, failClose;
  InstalledPlugin plugin(String id) => InstalledPlugin(
    'dev.test.p$id',
    '0.1.1',
    id * 64,
    true,
    serverConnection: true,
    navigationLabel: 'Plugin $id',
  );

  TestServerRuntime runtimeForPlugins() =>
      TestServerRuntime(pluginDirectory: '/fixture/plugins')
        ..passwordOnly = true
        ..capabilities = {'widget.echo', 'plugin.approvals', 'plugin.library'};

  setUp(() {
    operations = [];
    gates = {};
    failRelease = failClose = false;
    var sequence = 0;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'signIn') {
        return {
          'id': 'user:${'a' * 32}',
          'traffic': {'uploaded': 1, 'downloaded': 1, 'elapsedMicros': 1},
        };
      }
      if (call.method == 'cancel' || call.method == 'announcement') return null;
      final request = call.arguments['request'] as Map;
      final operation = request['operation'] as String;
      if (operation == 'presence') return null;
      operations.add(operation);
      final id = ++sequence;
      if (gates[operation] case final gate?) await gate.future;
      final base = {'sequence': id, 'widgetId': request['widgetId'] ?? id};
      switch (operation) {
        case 'release_foreground':
          expectSync(request.length, 1);
          return jsonEncode({
            'sequence': id,
            'status': failRelease ? 'rejected' : 'foreground_released',
          });
        case 'open':
        case 'action':
          final key = (request['sha256'] as String?)?[0] ?? 'a';
          return jsonEncode({
            ...base,
            'status': 'view',
            'revision': id,
            'view': {
              'text': 'Workspace',
              'syncAction': 'sync',
              'actions': [
                {'id': 'read', 'label': 'Read'},
              ],
            },
            if (operation == 'open') ...{
              'plugin': plugin(key).name,
              'remembered': true,
              'lifetimeSeconds': 1800,
              'granted': ['client.account.invoke', 'client.background.run'],
            },
            if (key != 'c')
              'pluginConnection': {
                'background': key == 'b',
                'traffic': {'uploaded': 4, 'downloaded': 5, 'elapsedMicros': 6},
              },
          });
        case 'separate':
          return jsonEncode({...base, 'status': 'separated'});
        case 'revoke_permissions':
          return jsonEncode({'sequence': id, 'status': 'permissions_revoked'});
        case 'close':
          if (failClose) {
            throw PlatformException(code: 'account_workspace_unavailable');
          }
          return jsonEncode({...base, 'status': 'closed'});
        default:
          fail('Unexpected operation $operation');
      }
    });
  });
  tearDown(() => messenger.setMockMethodCallHandler(channel, null));

  for (final leavePage in [false, true]) {
    testWidgets('enabling behind an automatic sync (leave page $leavePage)', (
      tester,
    ) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1100, 800);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final runtime = runtimeForPlugins();
      final root = ClientBridge(connection: runtime);
      final first = plugin('a'), second = plugin('b'), third = plugin('c');
      root.library.items = [first, second, third];
      await tester.pumpWidget(
        EkdysClient(
          bridge: root,
          accountCapabilities: testAccountCapabilities,
          accountStorage: TestServerPreferences(),
        ),
      );
      await tester.pumpAndSettle();
      final session = root.account!;
      await session.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await session.signIn({}), isTrue);
      await tester.pumpAndSettle();

      Future<void> tap(String key) async {
        await tester.tap(find.byKey(ValueKey(key)));
        await tester.pumpAndSettle();
      }

      ClientBridge ownerOf(InstalledPlugin item) => tester
          .widget<PluginManagerPanel>(find.byType(PluginManagerPanel))
          .ownerFor!(item);

      await tap('plugin-switch-${first.name}');
      await tap('navigation-plugins');
      await tap('plugin-switch-${second.name}');
      await tap('navigation-${first.name}');
      await tap('navigation-plugins');
      final sibling = ownerOf(second);
      expect(sibling.isActive(second), isTrue);
      expect(operations, ['open', 'separate', 'open']);

      final gate = gates['action'] = Completer<void>();
      final syncing = root.syncWorkspace(
        background: false,
        currentRound: () => true,
      );
      await tester.pump();
      expect(root.busy, isTrue);
      await tester.tap(find.byKey(ValueKey('plugin-switch-${third.name}')));
      await tester.pump();
      expect(session.busy, isTrue);
      expect(operations.last, 'action');
      if (leavePage) {
        await tap('navigation-settings');
        await tap('navigation-plugins');
      }
      gate.complete();
      await syncing;
      await tester.pumpAndSettle();
      if (leavePage) {
        expect(operations, ['open', 'separate', 'open', 'action', 'separate']);
        await tester.pumpWidget(const SizedBox.shrink());
        return;
      }
      await tap('navigation-plugins');
      final selected = ownerOf(third);
      expect(selected.isActive(third), isTrue);
      expect(root.isActive(first), isTrue);
      expect(sibling.isActive(second), isTrue);
      expect(operations, [
        'open',
        'separate',
        'open',
        'action',
        'separate',
        'open',
      ]);

      // Keep the bridge until its own release finishes, then drop the
      // listener without waiting for the entire account to sign out.
      final release = gates['close'] = Completer<void>();
      final stopping = sibling.stop();
      await tester.pump();
      expect(sibling.busy, isTrue);
      release.complete();
      await stopping;
      await tester.pumpAndSettle();
      expect(sibling.canReuse, isFalse);
      expect(selected.isActive(third), isTrue);

      await tap('plugin-switch-${second.name}');
      await tap('navigation-plugins');
      final replacement = ownerOf(second);
      expect(replacement, isNot(same(sibling)));
      expect(replacement.isActive(second), isTrue);
      await tap('navigation-${third.name}');
      await tap('navigation-plugins');
      await session.close();
      await tester.pumpAndSettle();
      expect(root.canReuse, isTrue);
      expect(selected.canReuse, isTrue);
      expect(replacement.canReuse, isFalse);
      await tester.pumpWidget(const SizedBox.shrink());
    });
  }

  group('shared runtime', () {
    setUp(() async {
      final runtime = runtimeForPlugins();
      account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      main = ClientBridge(connection: runtime)..account = account;
      owners = WorkspaceOwners((_) {})..add(main);
      account.addListener(() {
        for (final owner in owners.all) {
          owner.accountChanged();
        }
      });
      await account.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await account.signIn({}), isTrue);
    });

    tearDown(() async {
      await account.close();
      account.dispose();
      owners.dispose();
    });

    testWidgets('a separated sync blocks only its own plugin switch', (
      tester,
    ) async {
      final active = plugin('a');
      final next = plugin('b');
      main.library.items = [active, next];
      await main.enable(active);
      expect(main.needsSeparation, isTrue);
      expect(await main.separate(), isTrue);
      expect(main.needsSeparation, isFalse);
      final gate = gates['action'] = Completer<void>();
      final syncing = main.syncWorkspace(
        background: false,
        currentRound: () => true,
      );
      await tester.pump();
      expect(main.busy, isTrue);
      expect(account.busy, isFalse);
      expect(await main.separate(), isTrue);
      expect(operations, ['open', 'separate', 'action']);
      final enabled = <String>[];
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PluginManagerPanel(
              bridge: main,
              strings: ClientStrings.resolve(const Locale('en')),
              onAdd: () {},
              onShowWorkspace: () {},
              badgeHidden: (_) => false,
              onEnable: (item, _) async => enabled.add(item.name),
            ),
          ),
        ),
      );
      Finder toggle(InstalledPlugin item) =>
          find.byKey(ValueKey('plugin-switch-${item.name}'));
      expect(tester.widget<Switch>(toggle(active)).onChanged, isNull);
      expect(tester.widget<Switch>(toggle(next)).onChanged, isNotNull);
      await tester.tap(toggle(next));
      expect(enabled, [next.name]);
      main.library.busy = true;
      await tester.tap(toggle(next));
      expect(enabled, [next.name]);
      main.library.busy = false;
      gate.complete();
      await syncing;
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(toggle(active)).onChanged, isNotNull);
      await main.stop();
      expect(await main.separate(), isFalse);
      await tester.pumpWidget(const SizedBox.shrink());
    });

    test('retiring a session drops only unused sibling bridges', () async {
      final openWindow = ClientBridge.forWindow(main);
      final idle = ClientBridge.forWindow(main);
      owners
        ..add(openWindow)
        ..add(idle);
      await idle.enable(plugin('b'));
      final snapshot = owners.all;
      owners.releaseUnused({openWindow});
      expect(owners.forPlugin(plugin('b').name), same(idle));
      await account.close();
      owners.releaseUnused({openWindow});
      expect(snapshot, [main, openWindow, idle]);
      expect(owners.all, [main, openWindow]);
      expect(owners.forPlugin(plugin('b').name), isNull);
      expect(owners.hasWork(background: false), isFalse);
      expect(idle.canReuse, isFalse);
      expect(owners.availableWhere((owner) => owner != main), same(openWindow));
      expect(await account.signIn({}), isTrue);
      await openWindow.enable(plugin('a'));
      expect(owners.forPlugin(plugin('a').name), same(openWindow));
      expect(owners.hasWork(background: false), isTrue);
    });

    test(
      'a closing sibling cannot be reused or disposed until its receipt',
      () async {
        final sibling = ClientBridge.forWindow(main);
        owners.add(sibling);
        await sibling.enable(plugin('b'));
        final gate = gates['close'] = Completer<void>();
        final stopping = sibling.stop();
        expect(sibling.plugin, isEmpty);
        expect(sibling.busy, isTrue);
        expect(owners.availableWhere((owner) => owner != main), isNull);
        owners.releaseUnused({});
        expect(owners.all, contains(sibling));
        gate.complete();
        await stopping;
        expect(owners.availableWhere((owner) => owner != main), same(sibling));
        owners.releaseUnused({});
        expect(owners.all, [main]);
      },
    );

    test(
      'revoking permissions retains the empty owner until completion',
      () async {
        final sibling = ClientBridge.forWindow(main);
        final target = plugin('b');
        owners.add(sibling);
        main.library.items = [target];
        await sibling.enable(target);
        final gate = gates['revoke_permissions'] = Completer<void>();
        final revoking = sibling.revokeInstalled(target);
        await pumpEventQueue();
        expect(operations, ['open', 'close', 'revoke_permissions']);
        expect(sibling.plugin, isEmpty);
        expect(owners.availableWhere((owner) => owner == sibling), isNull);
        owners.releaseUnused({});
        expect(owners.all, contains(sibling));
        gate.complete();
        expect(await revoking, isNull);
        expect(sibling.status, BridgeStatus.revoked);
        main.runtime.busy = true;
        owners.releaseUnused({});
        expect(owners.all, [main]);
        main.runtime.busy = false;
      },
    );

    test(
      'one confirmed release for all windows, reconnect only on use',
      () async {
        await main.enable(plugin('a'));
        final view = main.view;
        expect(await main.separate(), isTrue);
        final other = ClientBridge.forWindow(main);
        final background = ClientBridge.forWindow(main);
        owners
          ..add(other)
          ..add(background);
        await other.enable(plugin('d'));
        await background.enable(plugin('b'));
        operations.clear();
        final release = gates['release_foreground'] = Completer<void>();
        owners.setHidden(true, tray: account);
        owners.setHidden(true, tray: account);
        await pumpEventQueue();
        expect(operations, ['release_foreground']);
        expect(main.foregroundSession, account.session);
        expect(main.pluginTraffic, isNotNull);
        release.complete();
        await pumpEventQueue();
        expect(main.view, same(view));
        for (final owner in [main, other]) {
          expect(owner.pluginConnected, isFalse);
          expect(owner.pluginTraffic, isNull);
          expect(owner.status, BridgeStatus.active);
        }
        expect(background.pluginConnection, PluginConnectionMode.background);
        expect(background.pluginTraffic, isNotNull);
        owners.setHidden(false);
        expect(operations, ['release_foreground']);
        await main.dispatch(main.view!.actions.single);
        expect(main.foregroundSession, account.session);
        expect(operations, ['release_foreground', 'action']);
      },
    );

    for (final key in ['b', 'c']) {
      test('no tray control without a foreground lease ($key)', () async {
        owners.setHidden(true, tray: account);
        owners.setHidden(false);
        await main.enable(plugin(key));
        owners.setHidden(true, tray: account);
        await pumpEventQueue();
        expect(operations, ['open']);
      });
    }

    test('an opening accepted after hiding releases its new lease', () async {
      final gate = gates['open'] = Completer<void>();
      final opening = main.enable(plugin('a'));
      owners.setHidden(true, tray: account);
      expect(operations, isNot(contains('release_foreground')));
      gate.complete();
      await opening;
      await pumpEventQueue();
      expect(operations, ['open', 'release_foreground']);
      expect(main.pluginConnected, isFalse);
      expect(main.status, BridgeStatus.active);
    });

    for (final resume in [true, false]) {
      test('pending action drains before release (resume $resume)', () async {
        await main.enable(plugin('a'));
        final gate = gates['action'] = Completer<void>();
        final action = main.dispatch(main.view!.actions.single);
        owners.setHidden(true, tray: account);
        if (resume) owners.setHidden(false);
        await pumpEventQueue();
        expect(operations, ['open', 'action']);
        gate.complete();
        await action;
        await pumpEventQueue();
        expect(operations, [
          'open',
          'action',
          if (!resume) 'release_foreground',
        ]);
        expect(main.pluginConnected, resume);
        expect(main.view?.revision, 2);
      });
    }

    test('failed release retires its account after a rapid resume', () async {
      await main.enable(plugin('a'));
      final gate = gates['release_foreground'] = Completer<void>();
      failRelease = true;
      owners.setHidden(true, tray: account);
      await pumpEventQueue();
      owners.setHidden(false);
      final queued = main.dispatch(main.view!.actions.single);
      gate.complete();
      await queued;
      await pumpEventQueue();
      expect(operations, ['open', 'release_foreground']);
      expect(account.session, isNull);
      expect(main.status, BridgeStatus.disconnected);
    });

    for (final stop in [false, true]) {
      test(
        'a resumed action waits for confirmed release (stop $stop)',
        () async {
          await main.enable(plugin('a'));
          final session = account.session;
          final gate = gates['release_foreground'] = Completer<void>();
          owners.setHidden(true, tray: account);
          await pumpEventQueue();
          owners.setHidden(false);
          final queued = main.dispatch(main.view!.actions.single);
          final stopping = stop ? main.stop() : null;
          expect(operations, ['open', 'release_foreground']);
          gate.complete();
          await queued;
          await stopping;
          await pumpEventQueue();
          expect(account.session, session);
          expect(operations, [
            'open',
            'release_foreground',
            stop ? 'close' : 'action',
          ]);
          expect(main.foregroundSession, stop ? isNull : session);
        },
      );
    }

    test('a stale release cannot retire the next account', () async {
      await main.enable(plugin('a'));
      final first = account.session;
      final gate = gates['release_foreground'] = Completer<void>();
      failRelease = true;
      owners.setHidden(true, tray: account);
      await pumpEventQueue();
      await account.close();
      owners.setHidden(false);
      final next = account.signIn({});
      gate.complete();
      expect(await next, isTrue);
      await main.enable(plugin('a'));
      expect(account.session, isNot(first));
      expect(main.foregroundSession, account.session);
      expect(operations, ['open', 'release_foreground', 'open']);
    });

    test('a queued foreground action cannot cross a second hide', () async {
      await main.enable(plugin('a'));
      final session = account.session;
      final gate = gates['release_foreground'] = Completer<void>();
      owners.setHidden(true, tray: account);
      await pumpEventQueue();
      owners.setHidden(false);
      final action = main.dispatch(main.view!.actions.single);
      owners.setHidden(true, tray: account);
      owners.setHidden(false);
      gate.complete();
      await action;
      await pumpEventQueue();
      expect(account.session, session);
      expect(operations, ['open', 'release_foreground']);
      expect(main.pluginConnected, isFalse);
      expect(main.status, BridgeStatus.active);
      expect(main.error, isNull);
    });

    test(
      'failed close before replacing a widget retires its account',
      () async {
        await main.enable(plugin('a'));
        failClose = true;
        await main.enable(plugin('d'));
        expect(account.session, isNull);
        expect(operations, ['open', 'close']);
      },
    );
  });
}
