import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/cli_connection.dart' show CliOperationError;
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/updates/client_updates.dart';
import 'package:ekdys_client/widgets/account/account_devices.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:ekdys_client/widgets/settings/settings_panel.dart';
import 'package:ekdys_client/widgets/settings/settings_row.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';
import 'support/server_connection.dart';
import 'support/widget_screenshots.dart';

const _channel = MethodChannel('app.ekdys/account');
const _account = 'user:0123456789abcdef0123456789abcdef';
const _identity = {
  'id': _account,
  'traffic': {'uploaded': 0, 'downloaded': 0, 'elapsedMicros': 1},
};
const _items = [
  {'id': '00000000000000000000000000000001', 'platform': 'macos'},
  {'id': '00000000000000000000000000000002', 'platform': 'android'},
];

class _Preferences extends TestServerPreferences {
  final unreadable = <String>{};
  @override
  Future<bool?> getBool(String key) async {
    if (unreadable.contains(key)) throw StateError('unavailable');
    return super.getBool(key);
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const capture = String.fromEnvironment('EKDYS_TEST_CAPTURE_DIR');
  test(
    'administrator devices are available without a plugin library',
    () async {
      final runtime = TestServerRuntime()
        ..passwordOnly = true
        ..administrator = true;
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(() {
        account.dispose();
        messenger.setMockMethodCallHandler(_channel, null);
      });
      final operations = <String>[];
      messenger.setMockMethodCallHandler(_channel, (call) async {
        if (call.method == 'signInAdministrator') {
          expect(call.arguments, isNot(contains('pluginLibrary')));
          return {
            'id': _account,
            'role': 'administrator',
            'status': {
              'state': 'ready',
              'generation': 1,
              'plugins': <String, Object?>{},
              'packageSelection': null,
              'resources': null,
            },
          };
        }
        expect(call.method, 'workspace');
        expect(call.arguments['attempt'], account.session);
        final operation = call.arguments['request']['operation'] as String;
        operations.add(operation);
        return switch (operation) {
          'presence' => jsonEncode({
            'status': 'presence',
            'listing': {'visible': true, 'devices': _items},
          }),
          'connection' => jsonEncode({
            'status': 'device_connection',
            'connection': null,
          }),
          _ => fail('unexpected account operation: $operation'),
        };
      });

      await account.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await account.signIn({}), isTrue);
      final owner = account.session!;
      expect(account.hasWorkspaceSession, isFalse);
      expect(account.hasDeviceSession, isTrue);
      await account.devices.refresh();
      expect(
        account.devices.devices.map((device) => device.id),
        _items.map((device) => device['id']),
      );
      await expectLater(
        account.workspace(owner, {'operation': 'open', 'sha256': 'a' * 64}),
        throwsA(
          isA<CliOperationError>().having(
            (error) => error.code,
            'code',
            'account_workspace_unavailable',
          ),
        ),
      );
      expect(
        await account.workspace(owner, {
          'operation': 'connection',
          'request': {'action': 'status'},
        }),
        {'status': 'device_connection', 'connection': null},
      );
      expect(operations, ['presence', 'connection']);
      expect(account.session, owner);
    },
  );

  testWidgets('queued discovery publishes only the latest visibility setting', (
    tester,
  ) async {
    final runtime = TestServerRuntime()..passwordOnly = true;
    final account = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    final release = Completer<void>();
    final visible = <bool>[];
    messenger.setMockMethodCallHandler(_channel, (call) async {
      if (call.method == 'signIn') return _identity;
      if (call.method == 'cancel') return null;
      if (call.method == 'announcement') {
        await release.future;
        return {'active': false, 'notice': null};
      }
      final request = call.arguments['request'];
      visible.add(request['platform'] != null);
      return jsonEncode({
        'status': 'presence',
        'listing': {'visible': visible.last, 'devices': []},
      });
    });
    addTearDown(() {
      account.dispose();
      messenger.setMockMethodCallHandler(_channel, null);
    });
    await account.saveServer(runtime.origin, utf8.encode('{}'));
    expect(await account.signIn({}), isTrue);
    await tester.pump(Duration.zero);
    await tester.pump(const Duration(seconds: 39));
    final read = account.readAnnouncement(showing: null, ack: null);
    await tester.pump(const Duration(seconds: 1));
    expect(account.devices.syncing, isTrue);
    await account.devices.setHidden(true);
    await account.devices.refresh();
    expect(visible, [true]);
    release.complete();
    await read;
    await tester.pump(const Duration(minutes: 5));
    expect(visible, [true, false]);
    expect(account.devices.failed, isFalse);
    expect(account.devices.syncing, isFalse);
  });

  testWidgets(
    'busy device discovery waits for the account instead of polling',
    (tester) async {
      final runtime = TestServerRuntime()..passwordOnly = true;
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      final release = Completer<void>();
      var listings = 0;
      messenger.setMockMethodCallHandler(_channel, (call) async {
        if (call.method == 'signIn') return _identity;
        if (call.method == 'cancel') return null;
        final request = call.arguments['request'];
        if (request['operation'] == 'connection') {
          await release.future;
          return jsonEncode({
            'status': 'device_connection',
            'connection': null,
          });
        }
        listings++;
        return jsonEncode({
          'status': 'presence',
          'listing': {'visible': true, 'devices': []},
        });
      });
      addTearDown(() {
        account.dispose();
        messenger.setMockMethodCallHandler(_channel, null);
      });
      await account.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await account.signIn({}), isTrue);
      await tester.pump(Duration.zero);
      expect(listings, 1);
      final holding = account.workspace(account.session!, {
        'operation': 'connection',
        'request': {'action': 'status'},
      });
      await tester.pump(const Duration(seconds: 3));
      await account.devices.refresh();
      await account.devices.refresh();
      await tester.pump(const Duration(milliseconds: 3500));
      expect(listings, 1);
      release.complete();
      await holding;
      await tester.pump(Duration.zero);
      expect(listings, 2);
      await tester.pump(const Duration(seconds: 39));
      expect(listings, 2);
      await tester.pump(const Duration(seconds: 1));
      expect(listings, 3);
    },
  );

  testWidgets(
    'online devices reflow across widths, text scales and persisted visibility',
    (tester) async {
      final storage = _Preferences()..unreadable.add('device.discovery.hidden');
      final runtime = TestServerRuntime()..passwordOnly = true;
      final connection = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      final directory = connection.devices;
      final platforms = <Object?>[];
      messenger.setMockMethodCallHandler(_channel, (call) async {
        if (call.method == 'signIn') return _identity;
        final request = call.arguments['request'];
        if (call.method != 'workspace' || request['operation'] != 'presence') {
          throw StateError('unexpected device operation');
        }
        platforms.add(request['platform']);
        return jsonEncode({
          'status': 'presence',
          'listing': {
            'visible': request['platform'] != null,
            'devices': _items,
          },
        });
      });
      addTearDown(() {
        connection.dispose();
        messenger.setMockMethodCallHandler(_channel, null);
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await connection.signIn({}), isTrue);
      expect(connection.hasDeviceSession, isTrue);
      expect(connection.hasWorkspaceSession, isFalse);
      await tester.pump(Duration.zero);
      expect(platforms, isEmpty);
      expect(directory.preferenceFailed, isTrue);
      storage.unreadable.clear();
      await directory.retryPreference();
      expect(platforms, [Platform.operatingSystem]);
      expect(directory.received, isTrue);

      if (capture.isNotEmpty) {
        await tester.runAsync(() async {
          for (final (family, path) in [
            ('Preview', const String.fromEnvironment('EKDYS_TEST_FONT')),
            ('MaterialIcons', const String.fromEnvironment('EKDYS_TEST_ICONS')),
          ]) {
            await (FontLoader(
                  family,
                )..addFont(File(path).readAsBytes().then(ByteData.sublistView)))
                .load();
          }
        });
      }
      final strings = ClientStrings.resolve(const Locale('zh'));
      final frame = GlobalKey();
      final settingsFrame = GlobalKey();
      final captureSettings = screenshotDirectory.isNotEmpty;
      if (captureSettings) await loadScreenshotFonts(tester);

      tester.view.devicePixelRatio = 1;
      Future<void> render(Size size, double scale, {String? name}) async {
        tester.view.physicalSize = size;
        await tester.pumpWidget(
          MaterialApp(
            theme: clientTheme(
              captureSettings ? Brightness.dark : Brightness.light,
              ThemeDocument.read({
                'name': 'Preview',
                'fontFamily': capture.isNotEmpty || captureSettings
                    ? 'Preview'
                    : null,
              }),
            ),
            builder: captureSettings
                ? (context, child) =>
                      RepaintBoundary(key: settingsFrame, child: child!)
                : null,
            home: Builder(
              builder: (context) => MediaQuery(
                data: MediaQuery.of(context)
                    .copyWith(textScaler: TextScaler.linear(scale)),
                child: RepaintBoundary(
                  key: frame,
                  child: Scaffold(
                    body: PageBody(
                      child: PageSection(
                        child: AccountDeviceList(
                          directory: directory,
                          strings: strings,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
        final first = tester.getCenter(find.text('macOS')),
            second = tester.getCenter(find.text('Android'));
        if (size.width < 600 || scale > 1.5) {
          expect(first.dy, lessThan(second.dy));
        } else {
          expect(first.dy, equals(second.dy));
        }
        if (capture.isNotEmpty && name != null) {
          await tester.runAsync(() async {
            final image =
                await (frame.currentContext!.findRenderObject()
                        as RenderRepaintBoundary)
                    .toImage(pixelRatio: 1.5);
            try {
              final bytes = (await image.toByteData(
                format: ui.ImageByteFormat.png,
              ))!;
              await File('$capture/$name.png').writeAsBytes(
                bytes.buffer.asUint8List(
                  bytes.offsetInBytes,
                  bytes.lengthInBytes,
                ),
              );
            } finally {
              image.dispose();
            }
          });
        }
      }

      await render(const Size(800, 260), 1, name: 'devices-desktop');
      expect(directory.connectionAvailable, isFalse);
      await render(const Size(360, 324), 1, name: 'devices-compact');
      await render(const Size(800, 480), 2);
      if (captureSettings) {
        await render(const Size(1200, 650), 1);
        const client = MethodChannel('app.ekdys/client');
        messenger.setMockMethodCallHandler(
          client,
          (call) async => call.method == 'getLaunchAtLogin' ? 'notFound' : null,
        );
        addTearDown(() => messenger.setMockMethodCallHandler(client, null));
        const keyboard = MethodChannel('app.ekdys/keyboard');
        messenger.setMockMethodCallHandler(keyboard, (call) async => null);
        addTearDown(() => messenger.setMockMethodCallHandler(keyboard, null));
      }
      final visibilitySwitch = find.byKey(const ValueKey('hide-this-device'));
      expect(visibilitySwitch, findsNothing);
      final themes = ThemeLibrary();
      final preferences = PresentationPreferences();
      final updates = ClientUpdates();
      addTearDown(themes.dispose);
      addTearDown(preferences.dispose);
      addTearDown(updates.dispose);
      final navigator = Navigator.of(
        tester.element(find.byType(AccountDeviceList)),
      );
      unawaited(
        navigator.push<void>(
          MaterialPageRoute(
            builder: (_) => Scaffold(
              body: SettingsPanel(
                strings: strings,
                preferences: preferences,
                theme: ThemeMode.system,
                themes: themes,
                updates: updates,
                account: connection,
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.ensureVisible(visibilitySwitch);
      expect(tester.widget<Switch>(visibilitySwitch).value, isFalse);
      expect(
        find.ancestor(
          of: visibilitySwitch,
          matching: find.byType(SettingsSwitchRow),
        ),
        findsOneWidget,
      );
      expect(find.text(strings.hiddenDeviceDetail), findsNothing);
      if (captureSettings) {
        expect(find.text(strings.launchAtLoginNotFound), findsNothing);
        await captureWidgetScreenshot(tester, settingsFrame, 'settings');
        final launchHelp = find.byTooltip(strings.launchAtLoginNotFound);
        await tester.tap(launchHelp);
        await tester.pumpAndSettle();
        expect(find.text(strings.launchAtLoginDescription), findsOneWidget);
        expect(find.text(strings.launchAtLoginNotFound), findsOneWidget);
        await captureWidgetScreenshot(
          tester,
          settingsFrame,
          'settings-launch-help',
        );
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
      }
      final help = find.byTooltip(strings.hiddenDeviceDetail);
      await tester.tap(help);
      await tester.pumpAndSettle();
      expect(find.text(strings.hiddenDeviceDetail), findsOneWidget);
      await captureWidgetScreenshot(
        tester,
        settingsFrame,
        'settings-device-help',
      );
      expect(directory.hidden, isFalse);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(find.text(strings.hiddenDeviceDetail), findsNothing);
      await tester.tap(find.text(strings.hideThisDevice));
      await tester.pumpAndSettle();
      expect(directory.hidden, isFalse);
      await tester.tap(visibilitySwitch);
      await tester.pumpAndSettle();
      expect(directory.hidden, isTrue);
      expect(tester.widget<Switch>(visibilitySwitch).value, isTrue);
      expect(platforms.last, isNull);
      navigator.pop();
      await tester.pumpAndSettle();
      expect(find.text('Android'), findsOneWidget);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      final beforeBackground = platforms.length;
      await tester.pump(const Duration(seconds: 81));
      expect(platforms, hasLength(beforeBackground));
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump(const Duration(milliseconds: 1));
      await tester.pump();
      expect(platforms, hasLength(beforeBackground + 1));
      final reopened = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      await reopened.devices.load();
      expect(reopened.devices.hidden, isTrue);
      reopened.dispose();
      storage.writeErrors.add(StateError('storage unavailable'));
      await expectLater(directory.setHidden(false), throwsStateError);
      expect(directory.hidden, isTrue);
      expect(directory.preferenceFailed, isTrue);
      expect(platforms.last, isNull);
      await directory.retryPreference();
      expect(directory.preferenceFailed, isFalse);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'device confirmation follows the current page and account session',
    (tester) async {
      final runtime = TestServerRuntime(pluginDirectory: '/synthetic/library')
        ..passwordOnly = true;
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      final directory = account.devices;
      final strings = ClientStrings.resolve(const Locale('en'));
      const id = '00000000000000000000000000000003';
      final peer = _items.last;
      final requests = <Map<String, dynamic>>[];
      Map<String, Object>? current;
      Completer<String>? blockedPresence;
      var presenceRequests = 0;
      Map<String, Object> confirmation(String direction, String state) => {
        'id': id,
        'device': peer,
        'direction': direction,
        'state': state,
      };
      String respond(Map<String, Object>? connection) => jsonEncode({
        'sequence': requests.length,
        'status': 'device_connection',
        'connection': connection,
      });
      String listing({required bool visible}) => jsonEncode({
        'sequence': presenceRequests,
        'status': 'presence',
        'listing': {
          'visible': visible,
          'devices': _items,
          'connectionStatus': {'connection': current},
        },
      });
      messenger.setMockMethodCallHandler(_channel, (call) async {
        if (call.method == 'signIn') return _identity;
        if (call.method == 'cancel') return null;
        expect(call.method, 'workspace');
        final payload = call.arguments['request'];
        if (payload['operation'] == 'presence') {
          presenceRequests++;
          final visible = payload['platform'] != null;
          expect(payload, {
            'operation': 'presence',
            'platform': visible ? Platform.operatingSystem : null,
          });
          if (!visible) current = null;
          if (blockedPresence case final pending?) return pending.future;
          return listing(visible: visible);
        }
        expect(payload['operation'], 'connection');
        final request = Map<String, dynamic>.from(payload['request'] as Map);
        requests.add(request);
        switch (request['action']) {
          case 'invite':
            expect(request, {'action': 'invite', 'device': peer['id']});
            current = confirmation('outgoing', 'pending');
          case 'accept':
            expect(request, {'action': 'accept', 'id': id});
            expect(current, confirmation('incoming', 'pending'));
            current = confirmation('incoming', 'confirmed');
          case 'close':
            expect(request, {'action': 'close', 'id': id});
            expect(current, isNotNull);
            current = null;
          default:
            fail('unexpected confirmation request');
        }
        return respond(current);
      });
      addTearDown(() {
        account.dispose();
        messenger.setMockMethodCallHandler(_channel, null);
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });
      tester.view.devicePixelRatio = 1;
      Future<void> render(double width, {bool showDevices = true}) async {
        tester.view.physicalSize = Size(width, 620);
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: SingleChildScrollView(
                child: showDevices
                    ? AccountDeviceList(directory: directory, strings: strings)
                    : const SizedBox.shrink(),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
      }

      Future<void> tap(Finder finder) async {
        await tester.ensureVisible(finder);
        await tester.tap(finder);
        await tester.pumpAndSettle();
      }

      await account.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await account.signIn({}), isTrue);
      final owner = account.session;
      await tester.pump();
      expect(requests, isEmpty);
      await render(800);
      final invite = find.byKey(ValueKey('invite-device-${peer['id']}'));
      await tap(invite);
      expect(find.text(strings.deviceConnectionPending), findsOneWidget);
      expect(directory.connection?.incoming, isFalse);
      await tap(find.text(strings.deviceConnectionCancel));
      expect(directory.connection, isNull);
      await tap(invite);
      current = confirmation('outgoing', 'confirmed');
      final beforePollActions = requests.length;
      final beforePollPresence = presenceRequests;
      await tester.pump(const Duration(seconds: 20));
      expect(presenceRequests, beforePollPresence);
      expect(find.text(strings.deviceConnectionPending), findsOneWidget);
      await tester.pump(const Duration(seconds: 20));
      await tester.pumpAndSettle();
      expect(presenceRequests, beforePollPresence + 1);
      expect(requests.length, beforePollActions);
      expect(find.text(strings.deviceConnectionConfirmed), findsOneWidget);
      await tap(find.text(strings.deviceConnectionEnd));
      expect(directory.connection, isNull);

      await render(320);
      current = confirmation('incoming', 'pending');
      await tap(find.byTooltip(strings.refreshDevices));
      expect(find.text(strings.deviceConnectionIncoming), findsOneWidget);
      await tap(find.text(strings.deviceConnectionDecline));
      expect(directory.connection, isNull);
      current = confirmation('incoming', 'pending');
      await tap(find.byTooltip(strings.refreshDevices));
      await tap(find.text(strings.deviceConnectionConfirm));
      expect(find.text(strings.deviceConnectionConfirmed), findsOneWidget);
      expect(directory.connection?.incoming, isTrue);

      final response = blockedPresence = Completer<String>();
      final beforeLatePresence = presenceRequests;
      final pending = directory.refresh();
      await tester.pump();
      expect(presenceRequests, beforeLatePresence + 1);
      await render(320, showDevices: false);
      expect(directory.connection, isNull);
      response.complete(listing(visible: true));
      blockedPresence = null;
      await pending;
      final beforeClosed = requests.length;
      await tester.pump(const Duration(seconds: 81));
      expect(requests.length, beforeClosed);
      expect(directory.connection, isNull);
      expect(account.session, owner);
      await render(320);
      expect(find.text(strings.deviceConnectionConfirmed), findsOneWidget);
      expect(account.session, owner);
      expect(find.byKey(const ValueKey('hide-this-device')), findsNothing);
      await directory.setHidden(true);
      await tester.pumpAndSettle();
      expect(directory.connection, isNull);
      expect(invite, findsNothing);
      await account.close();
      expect(directory.connection, isNull);
      await render(320, showDevices: false);
    },
  );

  test(
    'foreground requests take priority over queued automatic receipts',
    () async {
      final runtime = TestServerRuntime(pluginDirectory: '/synthetic/library')
        ..passwordOnly = true;
      final connection = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      final first = Completer<void>();
      final calls = <String>[];
      messenger.setMockMethodCallHandler(_channel, (call) async {
        if (call.method == 'signIn') return _identity;
        if (call.method == 'cancel') return null;
        final request = call.arguments['request'] as Map;
        if (request['operation'] == 'presence') return null;
        final action = request['action'] as String;
        calls.add(action);
        if (action == 'sync') await first.future;
        return jsonEncode({'status': 'view'});
      });
      addTearDown(() {
        connection.dispose();
        messenger.setMockMethodCallHandler(_channel, null);
      });
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await connection.signIn({}), isTrue);
      final owner = connection.session!;
      Future<void> send(String name, {bool automatic = true}) =>
          connection.workspace(owner, {
            'operation': 'action',
            'action': name,
            if (name == 'receipt') 'device': {},
          }, automatic: automatic);
      final sync = send('sync');
      final receipt = send('receipt');
      expect(connection.busy, isFalse);
      final user = send('user', automatic: false);
      expect(connection.busy, isTrue);
      expect(calls, ['sync']);
      first.complete();
      await Future.wait([sync, user, receipt]);
      expect(calls, ['sync', 'user', 'receipt']);
      expect(connection.pendingAutomation, isNull);
      expect(connection.busy, isFalse);
    },
  );

  test('plugin actions wait for a directory probe and an older endpoint keeps its account', () async {
    final runtime = TestServerRuntime(pluginDirectory: '/synthetic/library')
      ..passwordOnly = true;
    final connection = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    final started = Completer<void>();
    final reply = Completer<String>();
    final calls = <String>[];
    messenger.setMockMethodCallHandler(_channel, (call) async {
      if (call.method == 'signIn') return _identity;
      final operation = call.arguments['request']['operation'] as String;
      calls.add(operation);
      if (operation == 'presence') {
        started.complete();
        return reply.future;
      }
      return jsonEncode({'status': 'view'});
    });
    addTearDown(() {
      connection.dispose();
      messenger.setMockMethodCallHandler(_channel, null);
    });
    await connection.saveServer(runtime.origin, utf8.encode('{}'));
    expect(await connection.signIn({}), isTrue);
    final owner = connection.session!;
    final listing = connection.devices.refresh();
    await started.future;
    final action = connection.workspace(owner, {'operation': 'action'});
    expect(calls, ['presence']);
    reply.complete(
      jsonEncode({
        'status': 'rejected',
        'code': 'account_presence_unavailable',
      }),
    );
    await listing;
    expect(await action, {'status': 'view'});
    expect(connection.devices.unavailable, isTrue);
    expect(connection.session, owner);
    expect(calls, ['presence', 'action']);
  });

  test(
    'a late native result cannot restore the departed account directory',
    () async {
      final runtime = TestServerRuntime(pluginDirectory: '/synthetic/library')
        ..passwordOnly = true;
      final connection = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      final started = Completer<void>();
      final reply = Completer<String>();
      messenger.setMockMethodCallHandler(_channel, (call) async {
        if (call.method == 'signIn') return _identity;
        if (call.method == 'workspace') {
          started.complete();
          return reply.future;
        }
        return null;
      });
      addTearDown(() {
        connection.dispose();
        messenger.setMockMethodCallHandler(_channel, null);
      });
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await connection.signIn({}), isTrue);
      final pending = connection.devices.refresh();
      await started.future;
      await connection.close();
      reply.complete(
        jsonEncode({
          'status': 'presence',
          'listing': {'visible': true, 'devices': _items},
        }),
      );
      await pending;
      expect(connection.devices.devices, isEmpty);
      expect(connection.devices.received, isFalse);
    },
  );
}
