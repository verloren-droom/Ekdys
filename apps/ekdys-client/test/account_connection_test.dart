import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/account_platform.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/cli_connection.dart' show CliOperationError;
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:ekdys_client/display_text.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/account/account_panel.dart';
import 'package:ekdys_client/widgets/server/profile_moderation.dart';
import 'package:ekdys_client/widgets/server/server_admin_dialog.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/server_connection.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const platform = MethodChannel('app.ekdys/account');
  const id = 'user:1234567890abcdef1234567890abcdef';
  const sample = {'uploaded': 220, 'downloaded': 460, 'elapsedMicros': 1000000};
  const identity = {'id': id, 'traffic': sample};

  test(
    'native account support follows the installed channel and executable',
    () async {
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      expect(await AccountPlatform.capabilities(), isEmpty);
      for (final (reported, expected) in [
        (<String>[], <AccountCapability>{}),
        (['traySync'], <AccountCapability>{}),
        (['accountEmail'], <AccountCapability>{}),
        (['administratorSignIn', 'accountWorkspace'], <AccountCapability>{}),
        (['ordinarySignIn'], {AccountCapability.ordinarySignIn}),
        (
          [
            'ordinarySignIn',
            'administratorSignIn',
            'accountWorkspace',
            'accountEmail',
            'keepSessionWhenHidden',
            'traySync',
            'sessionUpgrade',
            'jsonPayloads',
            'futureCapability',
          ],
          AccountCapability.values.toSet(),
        ),
      ]) {
        messenger.setMockMethodCallHandler(platform, (call) async {
          expect(call.method, 'capabilities');
          return reported;
        });
        expect(await AccountPlatform.capabilities(), expected);
      }
    },
  );

  test('desktop management binds discovery, action and logout to the selected session', () async {
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final channel = AccountChannel(const {
      AccountCapability.jsonPayloads,
    }, () => 3);
    addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
    final digest = 'a' * 64;
    final selectors = ['b' * 64];
    messenger.setMockMethodCallHandler(platform, (call) async {
      final args = call.arguments as Map;
      expect(args['attempt'], 3);
      if (call.method == 'signIn') {
        expect(args.containsKey('management'), isFalse);
        expect(args['managementProfile'], 'admin');
        expect(args['managementDigest'], digest);
        expect(jsonDecode(args['managementSelectors']), selectors);
        return jsonEncode({'role': 'administrator'});
      }
      expect(args['connectionSha256'], digest);
      if (call.method == 'signOut') return null;
      expect(call.method, 'manageAdministrator');
      expect(jsonDecode(args['argument']), 'stop');
      return jsonEncode({'state': 'stopped'});
    });
    final reply = await channel.invokeMethod<Map>('signIn', {
      'attempt': 3,
      'management': {
        'profile': 'admin',
        'digest': digest,
        'selectors': selectors,
      },
    });
    expect(reply?['role'], 'administrator');
    final result = await channel.invokeMethod<Map>('manageAdministrator', {
      'connectionSha256': digest,
      'action': 'stop',
    });
    expect(result?['state'], 'stopped');
    await channel.invokeMethod<void>('signOut', {'connectionSha256': digest});
  });

  test(
    'desktop payloads bind commands to the session and keep avatars binary',
    () async {
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final channel = AccountChannel(const {
        AccountCapability.jsonPayloads,
      }, () => 9);
      final pixels = Uint8List.fromList([0, 40, 1, 2]);
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      messenger.setMockMethodCallHandler(platform, (call) async {
        final args = call.arguments as Map;
        expect(args['attempt'], 9);
        switch (call.method) {
          case 'profile':
            return [
              jsonEncode({'nickname': 'Member', 'traffic': sample}),
              pixels,
            ];
          case 'setAvatar':
            expect(args['pixels'], pixels);
            return jsonEncode({'published': false, 'traffic': sample});
          case 'workspace':
            expect(jsonDecode(args['argument']), {'operation': 'presence'});
            return '{"sequence":2}';
          case 'announcement':
            expect(jsonDecode(args['argument']), {
              'ack': null,
              'showing': null,
            });
            return 'null';
          case 'changePassword':
            return 'true';
          default:
            throw MissingPluginException();
        }
      });
      final profile = await channel.invokeMethod<Map>('profile');
      expect(profile?['pixels'], isA<Uint8List>());
      expect(profile?['pixels'], pixels);
      final submitted = await channel.invokeMethod<Map>('setAvatar', pixels);
      expect(submitted?['published'], isFalse);
      expect(
        await channel.invokeMethod<String>('workspace', {
          'attempt': 9,
          'request': {'operation': 'presence'},
        }),
        '{"sequence":2}',
      );
      expect(
        await channel.invokeMethod<Map>('announcement', {
          'ack': null,
          'showing': null,
        }),
        isNull,
      );
      expect(
        await channel.invokeMethod<bool>('changePassword', {'attempt': 9}),
        isTrue,
      );
    },
  );

  test('confirmed replacement changes server only after validating and saving the public profile', () async {
    final runtime = TestServerRuntime()..passwordOnly = true;
    final storage = TestServerPreferences();
    final connection = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: storage,
    );
    final calls = <String>[];
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(platform, (call) async {
      calls.add(call.method);
      return call.method == 'signIn' ? identity : null;
    });
    addTearDown(() {
      connection.dispose();
      messenger.setMockMethodCallHandler(platform, null);
    });
    final first = utf8.encode(jsonEncode({'origin': runtime.origin}));
    await connection.saveServer(null, first);
    expect(await connection.signIn({}), isTrue);
    final owner = connection.session;
    expect(
      await connection.saveServer(
        null,
        first,
        confirm: (p) async => !p.disconnectsAccount,
      ),
      isTrue,
    );
    expect(connection.session, owner);
    final old = storage.profile;
    runtime.origin = 'https://localhost:59721';
    runtime.digest = 'b' * 64;
    final next = utf8.encode(jsonEncode({'origin': runtime.origin}));
    expect(
      await connection.saveServer(
        null,
        next,
        confirm: (p) async {
          expect(p.disconnectsAccount, isTrue);
          return false;
        },
      ),
      isFalse,
    );
    storage.writeErrors.add(Exception('storage'));
    await expectLater(
      connection.saveServer(null, next, confirm: (_) async => true),
      throwsA(isA<PlatformException>()),
    );
    expect(storage.profile, old);
    expect(connection.session, owner);
    expect(calls, isNot(contains('cancel')));
    expect(
      await connection.saveServer(null, next, confirm: (_) async => true),
      isTrue,
    );
    expect(connection.session, isNull);
    expect(connection.origin, runtime.origin);
    expect(calls.where((c) => c == 'cancel'), hasLength(1));
    expect(await connection.signIn({}), isTrue);
    final waiting = Completer<void>();
    final decision = Completer<bool>();
    final importing = connection.saveServer(
      null,
      next,
      confirm: (_) {
        waiting.complete();
        return decision.future;
      },
    );
    await waiting.future;
    final closing = connection.close();
    decision.complete(false);
    expect(await importing, isFalse);
    await closing;
    expect(connection.session, isNull);
    expect(calls.where((c) => c == 'cancel'), hasLength(2));
  });

  test(
    'one import discovers services and stores only the account endpoint',
    () async {
      final runtime = TestServerBundleRuntime()
        ..services = {
          'registration': {
            'fields': {
              'registration_authority': '1' * 64,
              'registration_port': '59721',
            },
            'connectionSha256': '5' * 64,
            'mailConfigured': false,
          },
          'administrator': {
            'fields': {
              'origin': 'https://localhost:59723',
              'account_authority': '3' * 64,
              'account_role': 'administrator',
            },
            'connectionSha256': '3' * 64,
            'selectors': ['f' * 64],
          },
        };
      final storage = TestServerPreferences();
      final connection = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(connection.dispose);
      final bundle = {
        'formatVersion': 1,
        'account': {
          'origin': 'https://localhost:59720',
          'certificate': 'a' * 64,
          'account_authority': '1' * 64,
          'account_deployment': 'd' * 64,
        },
      };
      expect(
        await connection.saveServer(
          null,
          utf8.encode(jsonEncode(bundle)),
          confirm: (preview) async {
            expect(preview.certificate, 'a' * 64);
            expect(preview.origin, 'https://localhost:59720');
            return true;
          },
        ),
        isTrue,
      );
      expect(connection.selectedEntry, ServerEntry.account);
      expect(await connection.recheckConnection(), isTrue);
      expect(connection.canRegister, isTrue);
      expect(runtime.checks, [null, 'https://localhost:59720']);
      expect(connection.publicServerFields['registration_port'], '59721');
      expect(connection.publicServerFields['certificate'], 'a' * 64);
      expect(connection.publicServerFields['account_deployment'], 'd' * 64);
      expect(connection.publicServerFields['account_authority'], '1' * 64);
      expect(connection.serverOrigin, 'https://localhost:59720');

      final reopened = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(reopened.dispose);
      expect(await reopened.restoreServer(), isTrue);
      expect(await reopened.recheckConnection(), isTrue);
      expect(reopened.selectedEntry, ServerEntry.account);
      expect(reopened.administrator, isFalse);
      final saved = storage.profile;
      expect(jsonDecode(saved!), bundle);
      await storage.setString(
        'server.public-profile',
        jsonEncode({...bundle, 'selectedEntry': 'account'}),
      );
      expect(await reopened.restoreServer(), isTrue);
      expect(
        jsonDecode(utf8.decode(reopened.exportServerLoginProfile()!)),
        bundle,
      );
      await storage.setString('server.public-profile', saved);
      final unauthorized = [
        {...bundle, 'selectedEntry': 'administrator'},
        {
          ...bundle,
          'application': {'authority': '2' * 64, 'port': 59721},
        },
        {
          ...bundle,
          'administrator': {
            'authority': '3' * 64,
            'port': 59723,
            'certificate': 'b' * 64,
          },
        },
      ];
      for (final value in unauthorized) {
        await expectLater(
          reopened.saveServer(null, utf8.encode(jsonEncode(value))),
          throwsFormatException,
        );
        expect(storage.profile, saved);
        expect(reopened.selectedEntry, ServerEntry.account);
      }
      runtime.services = {
        'administrator': {
          'fields': {
            'origin': 'https://localhost:59723',
            'account_authority': '3' * 64,
            'account_role': 'administrator',
            'certificate': 'b' * 64,
          },
          'connectionSha256': '3' * 64,
          'selectors': ['f' * 64],
        },
      };
      await expectLater(reopened.recheckConnection(), throwsFormatException);
      expect(storage.profile, saved);
    },
  );

  testWidgets(
    'administrator requests work without email or an account plugin workspace',
    (tester) async {
      final runtime = TestServerRuntime(pluginDirectory: '/private/plugins')
        ..passwordOnly = true
        ..administrator = true;
      final connection = AccountConnection(
        capabilities: const {
          AccountCapability.ordinarySignIn,
          AccountCapability.administratorSignIn,
        },
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(connection.dispose);
      const status = {
        'state': 'ready',
        'generation': 1,
        'plugins': <String, Object?>{},
        'packageSelection': null,
        'resources': null,
      };
      final missing = Completer<Map<String, Object?>>();
      var reads = 0;
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(platform, (call) async {
        if (call.method == 'signInAdministrator') {
          final args = call.arguments as Map;
          expect(
            args.keys,
            isNot(contains(anyOf('emailLabels', 'pluginLibrary'))),
          );
          if (args.containsKey('switchFrom')) return null;
          return {'id': id, 'role': 'administrator', 'status': status};
        }
        expect(call.method, 'manageAdministrator');
        return ++reads == 1 ? missing.future : status;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await connection.signIn({}), isTrue);
      expect(connection.hasDeviceSession, isTrue);
      expect(connection.hasWorkspaceSession, isFalse);
      final owner = connection.session;
      final target = (await connection.prepareSwitch())!;
      expect(await connection.signIn({}, switchTarget: target), isFalse);
      expect(connection.session, owner);
      expect(connection.busy, isFalse);
      final pending = expectLater(
        connection.management?.service(ServerManagementAction.status),
        throwsA(
          isA<PlatformException>().having(
            (e) => e.code,
            'code',
            'account_management_timeout',
          ),
        ),
      );
      expect(connection.busy, isTrue);
      await tester.pump(const Duration(seconds: 18));
      await pending;
      expect(connection.busy, isFalse);
      expect(connection.administrator, isTrue);
      expect(
        await connection.management?.service(ServerManagementAction.status),
        status,
      );
      missing.complete({...status, 'generation': 9});
      await tester.pump();
      expect(connection.management!.status['generation'], 1);
    },
  );

  group('administrator receipts', () {
    late AccountConnection connection;
    late ServerManagement management;
    late Future<Object?> Function(Object action) respond;
    const status = {
      'state': 'ready',
      'generation': 1,
      'plugins': <String, Object?>{},
      'packageSelection': null,
      'resources': null,
      'registrationApprovals': true,
      'userDirectory': true,
    };
    final unknown = throwsA(
      isA<PlatformException>().having(
        (error) => error.code,
        'code',
        'account_management_unknown',
      ),
    );

    setUp(() async {
      final runtime = TestServerRuntime()
        ..passwordOnly = true
        ..administrator = true;
      connection = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      addTearDown(() {
        connection.dispose();
        messenger.setMockMethodCallHandler(platform, null);
      });
      messenger.setMockMethodCallHandler(platform, (call) async {
        switch (call.method) {
          case 'signInAdministrator':
            return {'id': id, 'role': 'administrator', 'status': status};
          case 'cancel':
            return null;
          case 'manageAdministrator':
            return respond(call.arguments['action']);
          default:
            throw StateError(call.method);
        }
      });
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await connection.signIn({}), isTrue);
      management = connection.management!;
    });

    test(
      'a service fault is visible only while stopped and clears on recovery',
      () async {
        const fault = {'serviceFailure': 'management_service_terminated'};
        respond = (_) async => {...status, ...fault};
        await expectLater(
          management.service(ServerManagementAction.status),
          throwsFormatException,
        );
        expect(management.status, status);
        respond = (_) async => {
          ...status,
          ...fault,
          'state': 'stopped',
          'plugins': null,
        };
        await management.service(ServerManagementAction.status);
        expect(management.status['serviceFailure'], fault['serviceFailure']);
        expect(
          await management.service(ServerManagementAction.restart),
          isNull,
        );
        respond = (_) async => {...status, 'generation': 2};
        await management.service(ServerManagementAction.status);
        expect(management.status['serviceFailure'], isNull);
      },
    );

    test(
      'a new login of the same account discards pending calls and counts',
      () async {
        final pending = Completer<Object?>();
        var calls = 0;
        respond = (action) async {
          calls++;
          if (action == 'status') return pending.future;
          return {'state': 'pending-count', 'pending': 3};
        };
        await management.refreshRegistrationCount();
        expect(management.pendingCount, 3);
        final old = management.service(ServerManagementAction.status);
        expect(connection.busy, isTrue);
        expect(await management.registrationMailDomains(), isNull);
        await connection.close();
        expect(connection.management, isNull);
        expect(await connection.signIn({}), isTrue);
        final current = connection.management!;
        expect(current.pendingCount, 0);
        expect(await management.service(ServerManagementAction.stop), isNull);
        final latest = Completer<Object?>();
        respond = (_) => latest.future;
        final refresh = current.service(ServerManagementAction.status);
        pending.complete({...status, 'generation': 99});
        expect(await old, isNull);
        expect(connection.busy, isTrue);
        expect(current.status['generation'], 1);
        expect(calls, 2);
        latest.complete({...status, 'generation': 2});
        await refresh;
        expect(current.status['generation'], 2);
        expect(connection.busy, isFalse);
      },
    );

    test(
      'background counts yield to active management without duplicate reads',
      () async {
        final started = Completer<void>();
        final count = Completer<Object?>();
        final calls = <Object>[];
        var notifications = 0;
        connection.addListener(() => notifications++);
        respond = (action) async {
          calls.add(action);
          if (action == 'status') return status;
          if (!started.isCompleted) started.complete();
          return count.future;
        };
        final poll = management.refreshRegistrationCount();
        await started.future;
        expect(connection.busy, isFalse);
        expect(await management.refreshRegistrationCount(), isNull);
        final foreground = management.service(ServerManagementAction.status);
        expect(connection.busy, isTrue);
        await management.refreshAvatarSubmissions();
        expect(calls, hasLength(1));
        count.complete({'state': 'pending-count', 'pending': 3});
        expect(await poll, 3);
        expect(await foreground, status);
        expect(calls.last, 'status');
        expect(connection.busy, isFalse);
        final last = notifications;
        expect(await management.refreshRegistrationCount(), 3);
        expect(notifications, last);
      },
    );

    test(
      'moderation policy snapshots words and confirms the full next revision',
      () async {
        final words = ['Hello', '一二'];
        final update = (
          revision: 4,
          avatarReview: true,
          nicknameFilter: false,
          words: words,
        );
        const receipt = {
          'revision': 5,
          'avatar_review': true,
          'nickname_filter': false,
          'words': ['Hello', '一二'],
        };
        respond = (action) async {
          expect(action, {
            'profile-moderation': {
              ...receipt,
              'operation': 'configure',
              'revision': 4,
            },
          });
          return receipt;
        };
        final result = management.profileModerationPolicy(update: update);
        words.clear();
        final policy = (await result)!;
        expect(policy.revision, 5);
        expect(policy.words, receipt['words']);
        expect(policy.words.clear, throwsUnsupportedError);
        for (final changed in [
          {'revision': 4},
          {'revision': 6},
          {'avatar_review': false},
          {'nickname_filter': true},
          {
            'words': ['一二', 'Hello'],
          },
          {'extra': true},
        ]) {
          respond = (_) async => {...receipt, ...changed};
          await expectLater(
            management.profileModerationPolicy(
              update: (
                revision: 4,
                avatarReview: true,
                nicknameFilter: false,
                words: policy.words,
              ),
            ),
            unknown,
          );
        }
        for (final invalid in [
          ['Support', 'ＳＵＰＰＯＲＴ'],
          [' x'],
          ['x '],
          ['我' * 17],
          [''],
        ]) {
          expect(ServerModeration.validWords(invalid), isFalse);
          respond = (_) async => {...receipt, 'words': invalid};
          await expectLater(
            management.profileModerationPolicy(),
            throwsFormatException,
          );
        }
      },
    );

    test(
      'only matching avatar confirmations consume pending submissions',
      () async {
        const row = (
          user: id,
          name: 'Reader',
          id: '1234567890abcdef1234567890abcdef',
          bytes: 64 * 64 * 4 + 2,
        );
        final second = 'b' * 32;
        respond = (_) async => {
          'submissions': [row.id, second],
        };
        await management.refreshAvatarSubmissions();
        expect(management.pendingAvatarSubmissions, {row.id, second});
        respond = (_) async => {
          'submissions': [row.id, row.id],
        };
        await expectLater(
          management.refreshAvatarSubmissions(),
          throwsFormatException,
        );
        for (final invalid in [
          {'submission': second, 'approved': true},
          {'submission': row.id, 'approved': false},
          {'submission': row.id, 'approved': true, 'extra': 1},
        ]) {
          respond = (_) async => invalid;
          await expectLater(
            management.decideAvatar(row, approve: true),
            unknown,
          );
          expect(management.pendingAvatarSubmissions, {row.id, second});
        }
        respond = (action) async {
          expect(action, {
            'profile-moderation': {
              'operation': 'decide',
              'user': id,
              'submission': row.id,
              'approve': true,
            },
          });
          return {'submission': row.id, 'approved': true};
        };
        expect(await management.decideAvatar(row, approve: true), isTrue);
        expect(management.pendingAvatarSubmissions, {second});
      },
    );

    testWidgets(
      'unknown moderation changes reconcile once without reopening the queue',
      (tester) async {
        final s = ClientStrings.resolve(const Locale('en'));
        final requests = <String>[];
        respond = (action) async {
          final job = (action as Map)['profile-moderation'] as Map;
          final operation = job['operation'] as String;
          requests.add(operation);
          return switch (operation) {
            'policy' => {
              'revision': requests.length > 1 ? 1 : 0,
              'avatar_review': requests.length > 1,
              'nickname_filter': false,
              'words': <String>[],
            },
            'configure' => {'revision': 999},
            'queue' => {'items': <Object>[], 'next': null},
            _ => throw StateError(operation),
          };
        };
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: SingleChildScrollView(
                child: ProfileModerationPanel(
                  connection: connection,
                  strings: s,
                ),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(requests, ['policy']);
        final toggle = find.byKey(const ValueKey(Icons.portrait_outlined));
        await tester.tap(toggle);
        await tester.pumpAndSettle();
        expect(find.text(s.accountManagementUnknown), findsOneWidget);
        expect(requests, ['policy', 'configure', 'policy']);
        expect(tester.widget<Switch>(toggle).value, isTrue);
        await tester.tap(find.text(s.close));
        await tester.pumpAndSettle();
        expect(requests, ['policy', 'configure', 'policy']);
        await tester.tap(find.text(s.avatarReviewQueue));
        await tester.pumpAndSettle();
        expect(find.text(s.avatarReviewEmpty), findsOneWidget);
        expect(requests, ['policy', 'configure', 'policy', 'queue']);
      },
    );

    test(
      'avatar pages require forward cursors and publish only complete receipts',
      () async {
        Map<String, Object> row(int n) => {
          'user': 'user:${n.toString().padLeft(32, '0')}',
          'name': 'Reader $n',
          'submission': n.toString().padLeft(32, '0'),
          'bytes': 64 * 64 * 4 + 2,
        };
        final first = row(1);
        final last = row(8);
        final page = [for (var i = 1; i <= 8; i++) row(i)];
        respond = (_) async => {'items': page, 'next': last['user']};
        final result = (await management.avatarReviewPage())!;
        expect(result.next, last['user']);
        expect(result.rows, hasLength(8));
        expect(result.rows.clear, throwsUnsupportedError);
        respond = (_) async => {
          'items': [first],
          'next': null,
        };
        await management.avatarReviewPage();
        expect(management.pendingAvatarSubmissions, {first['submission']});
        await expectLater(
          management.avatarReviewPage(after: result.next),
          throwsFormatException,
        );
        for (final invalid in [
          {
            'items': [first],
            'next': first['user'],
          },
          {
            'items': [last, first],
            'next': null,
          },
          {
            'items': [first, first],
            'next': null,
          },
          {
            'items': [
              first,
              {...last, 'submission': first['submission']},
            ],
            'next': null,
          },
          {
            'items': [
              first,
              {...last, 'name': 'unsafe\nname'},
            ],
            'next': null,
          },
          {'items': page, 'next': first['user']},
        ]) {
          respond = (_) async => invalid;
          await expectLater(
            management.avatarReviewPage(),
            throwsFormatException,
          );
          expect(management.pendingAvatarSubmissions, {first['submission']});
        }
      },
    );

    test(
      'avatar preview stops at cancellation or a mismatched fragment',
      () async {
        const row = (
          user: id,
          name: 'Reader',
          id: '1234567890abcdef1234567890abcdef',
          bytes: 64 * 64 * 4 + 2,
        );
        var calls = 0;
        var mismatch = false;
        respond = (action) async {
          calls++;
          expect(action, {
            'profile-moderation': {
              'operation': 'preview',
              'user': row.user,
              'submission': row.id,
              'offset': 0,
            },
          });
          return {
            'submission': row.id,
            'offset': mismatch ? 1 : 0,
            'pixels': base64Encode(Uint8List(2688)),
          };
        };
        expect(
          await management.avatarReviewPreview(
            row,
            onProgress: (received) {
              expect(received, 2688);
              return false;
            },
          ),
          isNull,
        );
        expect(calls, 1);
        mismatch = true;
        await expectLater(
          management.avatarReviewPreview(row, onProgress: (_) => true),
          throwsFormatException,
        );
        expect(calls, 2);
      },
    );

    testWidgets(
      'admin dialogs stop exposing private data when the session ends',
      (tester) async {
        await tester.pumpWidget(
          const MaterialApp(home: Scaffold(body: Text('Home'))),
        );
        final session = connection.session!;
        final context = tester.element(find.text('Home'));
        const dialog = AlertDialog(content: Text('Private preview'));
        final decisions = <bool?>[];
        unawaited(
          showServerAdminDialog<bool>(
            context,
            connection,
            session,
            dialog,
          ).then(decisions.add),
        );
        await tester.pumpAndSettle();
        expect(find.text('Private preview'), findsOneWidget);
        await tester.runAsync(connection.close);
        await tester.pumpAndSettle();
        expect(find.text('Private preview'), findsNothing);
        expect(decisions, [null]);
        expect(await tester.runAsync(() => connection.signIn({})), isTrue);
        expect(
          await showServerAdminDialog<bool>(
            tester.element(find.text('Home')),
            connection,
            session,
            dialog,
          ),
          isNull,
        );
        await tester.pumpAndSettle();
        expect(find.text('Private preview'), findsNothing);
      },
    );

    test(
      'approval pages enforce ordering and bind each decision to its request',
      () async {
        Map<String, Object?> entry(int n) => {
          'id': n.toString().padLeft(32, '0'),
          'mailbox': 'reader$n@example.test',
          'platform': null,
          'submitted': 1795431167,
        };
        final entries = [for (var i = 1; i <= 8; i++) entry(i)];
        final first = entries.first['id'] as String;
        final last = entries.last['id'] as String;
        Map<String, Object?> listed(List<Object?> rows, {String? next}) => {
          'state': 'listed',
          'required': true,
          'applications': rows,
          'next': next,
        };
        respond = (_) async => listed(entries, next: last);
        final result = (await management.registrationPage())!;
        expect(result.required, isTrue);
        expect(result.next, last);
        expect(result.rows.clear, throwsUnsupportedError);
        expect(result.rows.first.platform, isNull);
        expect(
          result.rows.first.submitted.millisecondsSinceEpoch,
          1795431167000,
        );
        await expectLater(
          management.registrationPage(after: last),
          throwsFormatException,
        );
        for (final invalid in [
          listed([entry(0)]),
          listed([entry(2), entry(1)]),
          listed([entry(1), entry(1)]),
          listed([entry(1)], next: first),
          listed(entries, next: first),
          listed([
            {...entry(1), 'submitted': 8640000000001},
          ]),
          listed([
            {...entry(1), 'mailbox': 'a\n@example.test'},
          ]),
          listed([
            {...entry(1), 'platform': 'unknown'},
          ]),
        ]) {
          respond = (_) async => invalid;
          await expectLater(
            management.registrationPage(),
            throwsFormatException,
          );
        }
        respond = (_) async => listed([entry(1)]);
        await management.registrationPage();
        expect(management.pendingRegistrationCount, 1);
        var calls = 0;
        respond = (_) async {
          calls++;
          return {'state': 'decided', 'id': last, 'approved': true};
        };
        await expectLater(
          management.decideRegistration(first, approve: true),
          unknown,
        );
        expect(calls, 1);
        expect(management.pendingRegistrationCount, 1);
        respond = (_) async => {
          'state': 'decided',
          'id': first,
          'approved': false,
        };
        expect(
          await management.decideRegistration(first, approve: false),
          isTrue,
        );
        expect(management.pendingRegistrationCount, 0);
      },
    );

    test('mail domain saves require the normalized selection', () async {
      const domains = ['QQ.COM', '163.com'];
      respond = (action) async {
        expect(action, {
          'registration': {'operation': 'set-mail-domains', 'domains': domains},
        });
        return {
          'state': 'mail-domains',
          'domains': ['163.com', 'qq.com'],
        };
      };
      expect(await management.registrationMailDomains(update: domains), [
        '163.com',
        'qq.com',
      ]);
      respond = (_) async => {
        'state': 'mail-domains',
        'domains': ['qq.com'],
      };
      await expectLater(
        management.registrationMailDomains(update: domains),
        unknown,
      );
      respond = (_) async => {
        'state': 'mail-domains',
        'domains': ['qq.com', 'qq.com'],
      };
      await expectLater(
        management.registrationMailDomains(),
        throwsFormatException,
      );
      respond = (_) async => {'state': 'mail-domains', 'domains': <String>[]};
      expect(
        await management.registrationMailDomains(update: const []),
        isEmpty,
      );
    });

    test(
      'file transfer saves verify the selected limit and revision',
      () async {
        const update = (revision: 7, enabled: true, maxBytes: '1024');
        const receipt = {'revision': 8, 'enabled': true, 'maxBytes': '1024'};
        respond = (_) async => receipt;
        expect(await management.fileTransferPolicy(update: update), receipt);
        for (final result in [
          {...receipt, 'revision': 9},
          {...receipt, 'maxBytes': '2048'},
          {...receipt, 'enabled': false},
          null,
        ]) {
          respond = (_) async => result;
          await expectLater(
            management.fileTransferPolicy(update: update),
            unknown,
          );
        }
        respond = (_) async => {
          'state': 'rejected',
          'code': 'file_transfer_policy_changed',
        };
        await expectLater(
          management.fileTransferPolicy(update: update),
          throwsA(
            isA<PlatformException>().having(
              (error) => error.code,
              'code',
              'file_transfer_policy_changed',
            ),
          ),
        );
      },
    );

    testWidgets(
      'a missing write receipt expires once and late success is ignored',
      (tester) async {
        final pending = Completer<Object?>();
        var writes = 0;
        respond = (action) {
          expect(action, 'stop');
          writes++;
          return pending.future;
        };
        final expired = expectLater(
          management.service(ServerManagementAction.stop),
          unknown,
        );
        await tester.pump(const Duration(seconds: 18));
        await expired;
        pending.complete({...status, 'state': 'stopped', 'plugins': null});
        await tester.pump();
        expect(management.status['state'], 'ready');
        expect(connection.busy, isFalse);
        expect(writes, 1);
      },
    );
  });

  test('administrator native apply requires a stopped service and submits the selected digests', () async {
    final runtime = TestServerRuntime()
      ..passwordOnly = true
      ..administrator = true;
    final connection = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    final current = 'a' * 64;
    final candidate = 'b' * 64;
    final selection = (current: current, candidate: candidate);
    final status = <String, Object?>{
      'state': 'ready',
      'generation': 1,
      'plugins': <String, Object?>{},
      'packageSelection': null,
      'resources': null,
      'nativeUpdate': true,
    };
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final requests = <Object?>[];
    messenger.setMockMethodCallHandler(platform, (call) async {
      if (call.method == 'signInAdministrator') {
        return {'id': id, 'role': 'administrator', 'status': status};
      }
      final action = (call.arguments as Map)['action'];
      requests.add(action);
      if (action == 'check-native-update') {
        return {'state': 'native-update-checked'};
      }
      if (action == 'stop') {
        return {...status, 'state': 'stopped', 'plugins': null};
      }
      expect(action, {
        'apply-native-update': {'current': current, 'candidate': candidate},
      });
      return {
        'state': 'native-update-applied',
        'current': candidate,
        'restartRequired': true,
      };
    });
    addTearDown(() {
      connection.dispose();
      messenger.setMockMethodCallHandler(platform, null);
    });
    await connection.saveServer(runtime.origin, utf8.encode('{}'));
    expect(await connection.management?.nativeUpdate(), isNull);
    expect(await connection.signIn({}), isTrue);
    expect(
      await connection.management?.nativeUpdate(selection: selection),
      isNull,
    );
    expect(requests, isEmpty);
    expect(
      (await connection.management?.nativeUpdate())?['state'],
      'native-update-checked',
    );
    await connection.management?.service(ServerManagementAction.stop);
    expect(
      (await connection.management?.nativeUpdate(
        selection: selection,
      ))?['current'],
      candidate,
    );
    expect(requests, hasLength(3));
  });

  test('account switching commits only an authenticated target', () async {
    const other = 'user:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb';
    final runtime = TestServerBundleRuntime(
      pluginDirectory: '/synthetic/plugin-library',
    );
    final storage = TestServerPreferences();
    final connection = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: storage,
    );
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    addTearDown(() {
      connection.dispose();
      messenger.setMockMethodCallHandler(platform, null);
    });
    var outcome = 'cancel';
    var invoked = 0;
    messenger.setMockMethodCallHandler(platform, (call) async {
      if (call.method == 'workspace') {
        expect(call.arguments['attempt'], connection.session);
        return jsonEncode({'status': 'closed'});
      }
      if (call.method != 'signIn') {
        throw StateError('Unexpected native operation');
      }
      invoked++;
      final fields = call.arguments as Map;
      if (invoked == 1) {
        expect(fields.containsKey('switchFrom'), isFalse);
        return identity;
      }
      expect(fields['switchFrom'], connection.session);
      expect(connection.id, invoked < 5 ? id : other);
      if (invoked < 5) {
        expect(fields['origin'], 'https://localhost:59722');
      }
      return switch (outcome) {
        'cancel' => null,
        'invalid' => throw PlatformException(code: 'account_connection_failed'),
        'other' => {'id': other, 'traffic': sample},
        'back' when fields['restoreUser'] == id => identity,
        _ => throw StateError('Unexpected switch arguments'),
      };
    });
    final bundle = {
      'formatVersion': 1,
      'account': {
        'origin': 'https://localhost:59720',
        'certificate': 'a' * 64,
        'account_authority': '1' * 64,
        'account_deployment': 'd' * 64,
      },
    };
    expect(
      await connection.saveServer(null, utf8.encode(jsonEncode(bundle))),
      isTrue,
    );
    expect(await connection.recheckConnection(), isTrue);
    final labels = ClientStrings.resolve(const Locale('en')).signInLabels;
    expect(await connection.signIn(labels), isTrue);
    final active = connection.session;
    final original = storage.profile;
    runtime.checks.clear();
    final target = (await connection.prepareServerSwitch(
      utf8.encode(
        jsonEncode({
          ...bundle,
          'account': {
            ...bundle['account'] as Map<String, String>,
            'origin': 'https://localhost:59722',
            'account_authority': '2' * 64,
          },
        }),
      ),
      confirm: (preview) async {
        expect(runtime.checks, [null]);
        expect(preview.origin, 'https://localhost:59722');
        return true;
      },
    ))!;
    expect(await connection.checkSwitchTarget(target), isTrue);
    expect(runtime.checks, [null, 'https://localhost:59722']);
    expect(await connection.signIn(labels, switchTarget: target), isFalse);
    expect(connection.session, active);
    expect(connection.id, id);
    expect(storage.profile, original);
    expect(await connection.workspace(active!, {'operation': 'close'}), {
      'status': 'closed',
    });
    expect(connection.busy, isFalse);

    outcome = 'invalid';
    await expectLater(
      connection.signIn(labels, switchTarget: target),
      throwsA(isA<PlatformException>()),
    );
    expect(connection.session, active);
    expect(connection.id, id);
    expect(storage.profile, original);

    outcome = 'other';
    expect(await connection.signIn(labels, switchTarget: target), isTrue);
    expect(connection.id, other);
    expect(await connection.checkSwitchTarget(target), isFalse);
    expect(await connection.signIn(labels, switchTarget: target), isFalse);
    expect(connection.session, isNot(active));
    expect(connection.serverOrigin, 'https://localhost:59722');
    final saved = (await connection.recentLogins()).firstWhere(
      (login) => login.account == id,
    );
    final previous = (await connection.prepareSwitch(login: saved))!;
    outcome = 'back';
    expect(await connection.signIn(labels, switchTarget: previous), isTrue);
    expect(connection.id, id);
    expect(connection.selectedEntry, ServerEntry.account);
    expect(invoked, 5);
  });

  test('a late connection check cannot update a replacement session', () async {
    final runtime = TestServerRuntime()..passwordOnly = true;
    final account = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    addTearDown(() {
      account.dispose();
      messenger.setMockMethodCallHandler(platform, null);
    });
    final started = Completer<void>();
    final response = Completer<Object>();
    messenger.setMockMethodCallHandler(platform, (call) async {
      if (call.method == 'signIn') return identity;
      if (call.method == 'cancel') return null;
      expect(call.method, 'checkSession');
      started.complete();
      return response.future;
    });
    await account.saveServer(runtime.origin, utf8.encode('{}'));
    expect(await account.signIn({}), isTrue);
    final check = account.recheckConnection();
    await started.future;
    await account.close();
    expect(account.profileStatus, ServerStatus.saved);
    expect(await account.signIn({}), isTrue);
    response.complete(sample);
    expect(await check, isFalse);
    expect(account.profileStatus, ServerStatus.saved);
  });

  test('sibling workspace releases share one channel and stay bound to their session', () async {
    final runtime = TestServerRuntime(
      pluginDirectory: '/synthetic/plugin-library',
    )..passwordOnly = true;
    final account = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final started = Completer<void>();
    final resume = Completer<void>();
    final requests = <int>[];
    var inFlight = 0;
    messenger.setMockMethodCallHandler(platform, (call) async {
      if (call.method == 'signIn') return identity;
      if (call.method == 'cancel') return null;
      expect(call.method, 'workspace');
      expect(call.arguments['attempt'], account.session);
      final request = call.arguments['request'] as Map;
      final widget = request['widgetId'] as int;
      expect(inFlight++, 0);
      requests.add(widget);
      if (widget == 1) {
        started.complete();
        await resume.future;
      } else {
        await Future<void>.delayed(Duration.zero);
      }
      inFlight--;
      return jsonEncode({
        'status': 'closed',
        'sequence': requests.length,
        'widgetId': widget,
      });
    });
    addTearDown(() {
      account.dispose();
      messenger.setMockMethodCallHandler(platform, null);
    });
    await account.saveServer(runtime.origin, utf8.encode('{}'));
    expect(await account.signIn({}), isTrue);
    final owner = account.session!;
    Future<Map<String, dynamic>> release(int widget) =>
        account.workspace(owner, {'operation': 'close', 'widgetId': widget});
    final first = release(1);
    await started.future;
    final siblings = Future.wait([
      for (var widget = 2; widget <= 8; widget++) release(widget),
    ]);
    resume.complete();
    expect((await first)['widgetId'], 1);
    expect(
      (await siblings).map((reply) => reply['widgetId']),
      orderedEquals([2, 3, 4, 5, 6, 7, 8]),
    );
    expect(requests, orderedEquals([1, 2, 3, 4, 5, 6, 7, 8]));
    expect(account.session, owner);
    await account.close();
    expect(await account.signIn({}), isTrue);
    await expectLater(release(9), throwsA(isA<CliOperationError>()));
    expect(requests.length, 8);
  });

  test(
    'workspace views and traffic follow the authenticated account',
    () async {
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final runtime =
          TestServerRuntime(pluginDirectory: '/synthetic/plugin-library')
            ..passwordOnly = true
            ..capabilities = {'widget.echo', 'plugin.library'};
      final bridge = ClientBridge(connection: runtime);
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      bridge.account = account;
      account.addListener(bridge.accountChanged);
      addTearDown(() {
        account.removeListener(bridge.accountChanged);
        account.dispose();
        bridge.dispose();
        messenger.setMockMethodCallHandler(platform, null);
      });
      final plugin = InstalledPlugin(
        'dev.test.chat',
        '0.1.1',
        'a' * 64,
        true,
        serverConnection: true,
      );
      await account.saveServer(runtime.origin, utf8.encode('{}'));
      var sequence = 0;
      final actionStarted = Completer<void>();
      final actionReply = Completer<String>();
      messenger.setMockMethodCallHandler(platform, (call) async {
        switch (call.method) {
          case 'signIn':
            expect(call.arguments['pluginLibrary'], runtime.pluginDirectory);
            return identity;
          case 'cancel':
            return null;
          case 'workspace':
            expect(call.arguments['attempt'], account.session);
            final request = call.arguments['request'] as Map;
            sequence += 1;
            switch (request['operation']) {
              case 'open':
                expect(request, {'operation': 'open', 'sha256': plugin.sha256});
                return jsonEncode({
                  'sequence': sequence,
                  'widgetId': sequence,
                  'status': 'consent',
                  'plugin': plugin.name,
                  'confirmationSeconds': 60,
                  'lifetimeSeconds': 1800,
                  'permissions': [
                    {
                      'capability': 'client.account.invoke',
                      'scope': 'self',
                      'purpose': 'Use account',
                      'required': false,
                    },
                  ],
                });
              case 'consent':
                return jsonEncode({
                  'sequence': sequence,
                  'widgetId': 1,
                  'status': 'view',
                  'revision': 1,
                  'pluginConnection': {'traffic': sample},
                  'view': {
                    'text': 'Hello',
                    'actions': [
                      {'id': 'refresh', 'label': 'Refresh'},
                    ],
                  },
                });
              case 'action':
                actionStarted.complete();
                return actionReply.future;
              default:
                fail('unexpected operation');
            }
          default:
            fail('unexpected account method ${call.method}');
        }
      });
      expect(await account.signIn({}), isTrue);
      await bridge.enable(plugin);
      expect(await bridge.consent(1, ['client.account.invoke']), isTrue);
      expect(bridge.isActive(plugin), isTrue);
      expect(bridge.pluginConnected, isTrue);
      expect(bridge.pluginTraffic?.downloaded, 460);
      final action = bridge.dispatch(bridge.view!.actions.single);
      await actionStarted.future;
      await account.close();
      actionReply.complete(
        jsonEncode({
          'sequence': sequence,
          'widgetId': 1,
          'status': 'view',
          'revision': 2,
          'view': {'text': 'Late reply', 'actions': []},
        }),
      );
      await action;
      expect(bridge.view, isNull);
      expect(bridge.pluginConnected, isFalse);
      expect(bridge.pluginTraffic, isNull);
    },
  );

  test('nicknames enforce the UTF-8 limit and reject invisible characters', () {
    expect(validNickname(''), isTrue);
    expect(validNickname('小 明'), isTrue);
    expect(validNickname('😀' * 32), isTrue);
    for (final value in [
      '😀' * 33,
      '管理员',
      '管 理 员',
      '管理員',
      'AdminIStrator',
      'Ａｄｍｉｎ',
      '管\u200B理员',
      '\u0301',
      '管\u0301理员',
      'Adm\u0301in',
      'A\u034Fdmin',
      'valid\u200Btext',
      'a\u200Db',
      '\u2800',
      'a\ufff0b',
      ' leading',
    ]) {
      expect(validNickname(value), isFalse);
    }
  });

  testWidgets(
    'pending portrait can be withdrawn during cooldown; a declined nickname stays visible',
    (tester) async {
      final runtime = TestServerRuntime()..passwordOnly = true;
      final connection = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(connection.dispose);
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      var pending = true;
      final submission = 'cd' * 16;
      messenger.setMockMethodCallHandler(platform, (call) async {
        switch (call.method) {
          case 'signIn':
            return identity;
          case 'profile':
            return {
              'nickname': 'River',
              'mailbox': 'river@example.test',
              'pixels': null,
              'traffic': sample,
              'moderation': {
                'avatar': pending ? 'pending' : 'withdrawn',
                'avatarWait': 55,
                'submission': pending ? submission : null,
                'nickname': 'rejected',
                'nicknameWait': 42,
              },
            };
          case 'withdrawAvatar':
            expect(call.arguments, submission);
            expect(pending, isTrue);
            pending = false;
            return {'accepted': true, 'traffic': sample};
          case 'cancel':
            return null;
          default:
            fail('unexpected operation ${call.method}');
        }
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await connection.signIn({}), isTrue);
      expect(await connection.refreshProfile(), isTrue);
      final s = ClientStrings.resolve(const Locale('en'));
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: AccountPanel(
              connection: connection,
              owner: id,
              strings: s,
              onSignOut: () {},
            ),
          ),
        ),
      );
      expect(find.byTooltip(s.avatarPending), findsOneWidget);
      expect(find.byTooltip(s.nicknameRejected), findsOneWidget);
      expect(find.text('River'), findsOneWidget);
      final roleRow = find.ancestor(
        of: find.byKey(const ValueKey('account-role')),
        matching: find.byType(OverflowBar),
      );
      expect(
        find.descendant(
          of: roleRow,
          matching: find.byKey(const ValueKey('account-check-session')),
        ),
        findsOneWidget,
      );
      expect(
        find.byKey(const ValueKey('account-server-management')),
        findsNothing,
      );
      expect(
        tester
            .widget<IconButton>(
              find.byKey(const ValueKey('account-change-avatar')),
            )
            .onPressed,
        isNull,
      );
      expect(
        find.byKey(const ValueKey('account-change-nickname')),
        findsNothing,
      );
      expect(
        find.byKey(const ValueKey('nickname-review-status')),
        findsOneWidget,
      );
      await tester.tap(find.byKey(const ValueKey('avatar-review-status')));
      await tester.pumpAndSettle();
      await tester.tap(find.text(s.withdrawProfileRequest));
      await tester.pumpAndSettle();
      expect(pending, isFalse);
      expect(find.byTooltip(s.avatarWithdrawn), findsOneWidget);
      expect(find.text(s.withdrawProfileRequest), findsNothing);
      expect(await connection.withdrawAvatar(submission), isFalse);
      expect(
        tester
            .widget<IconButton>(
              find.byKey(const ValueKey('account-change-avatar')),
            )
            .onPressed,
        isNull,
      );
      await tester.pumpWidget(const SizedBox());
    },
  );

  testWidgets('the account page edits only the current profile', (
    tester,
  ) async {
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final runtime = TestServerRuntime()..passwordOnly = true;
    final connection = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    addTearDown(connection.dispose);
    await connection.saveServer(runtime.origin, utf8.encode('{}'));
    var saved = '小明';
    messenger.setMockMethodCallHandler(platform, (call) async {
      switch (call.method) {
        case 'signIn':
          return identity;
        case 'profile':
          return {
            'nickname': saved,
            'mailbox': 'member@example.test',
            'moderation': {
              'avatar': 'none',
              'nickname': 'none',
              'avatarWait': 0,
              'nicknameWait': 0,
              'submission': null,
            },
            'pixels': null,
            'traffic': sample,
          };
        case 'setNickname':
          final draft = call.arguments as String;
          if (draft == 'Rejected') {
            return {'accepted': false, 'traffic': sample};
          }
          saved = draft.isEmpty ? 'User-bbbbbbbb' : draft;
          return {'accepted': true, 'traffic': sample};
        case 'signOut':
          return sample;
        default:
          fail('unexpected account method ${call.method}');
      }
    });
    addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
    await connection.signIn({});
    expect(await connection.refreshProfile(), isTrue);
    final strings = ClientStrings.resolve(const Locale('en'));
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: AccountPanel(
            connection: connection,
            owner: id,
            strings: strings,
            onSignOut: connection.signOut,
          ),
        ),
      ),
    );
    expect(find.text('小明'), findsOneWidget);
    expect(find.text('member@example.test'), findsOneWidget);
    expect(find.text(id), findsOneWidget);
    Future<void> edit(String value) async {
      await tester.tap(find.byKey(const ValueKey('account-change-nickname')));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byKey(const ValueKey('account-nickname-input')),
        value,
      );
      await tester.pumpAndSettle();
    }

    await edit('a\u200Bb');
    final save = find.widgetWithText(FilledButton, strings.save);
    final closeError = find.widgetWithText(TextButton, strings.close);
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(find.text(strings.accountNicknameInvalid), findsOneWidget);
    await tester.tap(closeError);
    await tester.pumpAndSettle();
    await tester.enterText(
      find.byKey(const ValueKey('account-nickname-input')),
      'New name',
    );
    await tester.pumpAndSettle();
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(connection.nickname, 'New name');

    await edit('Rejected');
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(find.text(strings.accountNicknameFailed), findsOneWidget);
    expect(connection.nickname, 'New name');
    await tester.tap(closeError);
    await tester.pumpAndSettle();

    await edit('');
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(connection.nickname, 'User-bbbbbbbb');
    expect(find.text(strings.accountNicknameFailed), findsNothing);

    expect(await connection.setNickname('End session'), isTrue);
    await connection.signOut();
    await tester.pumpAndSettle();
    expect(connection.nickname, isNull);
    expect(connection.id, isNull);
  });

  test(
    'the native account window receives only labels and the verified selection',
    () async {
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final runtime = TestServerRuntime()
        ..passwordOnly = true
        ..registration = true;
      final connection = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(connection.dispose);
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      final s = ClientStrings.resolve(const Locale('en'));
      final dismissal = Completer<void>();
      var requests = 0;
      messenger.setMockMethodCallHandler(platform, (call) async {
        if (call.method == 'cancel') return null;
        expect(call.method, 'signIn');
        requests++;
        final args = call.arguments as Map;
        expect(args, containsPair('publicProfile', '{}'));
        expect(args, containsPair('connectionSha256', runtime.digest));
        expect(args['emailLabels'], s.accountEmailLabels);
        expect(
          args.keys.toSet().intersection({
            'mailbox',
            'code',
            'proof',
            'newPassword',
            'query',
          }),
          isEmpty,
        );
        await dismissal.future;
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      final completed = connection.signIn(
        s.signInLabels,
        emailLabels: s.accountEmailLabels,
      );
      await Future<void>.delayed(Duration.zero);
      expect(connection.busy, isTrue);
      expect(
        await connection.signIn(
          s.signInLabels,
          emailLabels: s.accountEmailLabels,
        ),
        isFalse,
      );
      expect(requests, 1);
      dismissal.complete();
      expect(await completed, isFalse);
      expect(connection.busy, isFalse);
      expect(connection.id, isNull);
    },
  );

  for (final (email, workspace) in [
    (false, false),
    (true, false),
    (false, true),
  ]) {
    test(
      'ordinary sign-in has independent email ($email) and workspace ($workspace)',
      () async {
        final messenger =
            TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
        final runtime = TestServerRuntime(pluginDirectory: '/private/plugins')
          ..passwordOnly = true
          ..registration = true;
        final connection = AccountConnection(
          capabilities: {
            AccountCapability.ordinarySignIn,
            if (email) AccountCapability.accountEmail,
            if (workspace) AccountCapability.accountWorkspace,
          },
          runtime: runtime,
          storage: TestServerPreferences(),
        );
        addTearDown(connection.dispose);
        await connection.saveServer(runtime.origin, utf8.encode('{}'));
        expect(connection.canSignIn, isTrue);
        expect(connection.canRegister, email);
        messenger.setMockMethodCallHandler(platform, (call) async {
          if (call.method == 'cancel') return null;
          expect(call.method, 'signIn');
          final args = call.arguments as Map;
          expect(args['connectionSha256'], runtime.digest);
          expect(args.containsKey('emailLabels'), email);
          expect(args.containsKey('management'), isFalse);
          expect(
            args['pluginLibrary'],
            workspace ? runtime.pluginDirectory : null,
          );
          return {
            'id': 'user:${'a' * 32}',
            'traffic': {'uploaded': 1, 'downloaded': 1, 'elapsedMicros': 1},
          };
        });
        addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
        final s = ClientStrings.resolve(const Locale('en'));
        expect(
          await connection.signIn(
            s.signInLabels,
            emailLabels: s.accountEmailLabels,
          ),
          isTrue,
        );
        expect(connection.hasDeviceSession, isTrue);
        expect(connection.hasWorkspaceSession, workspace);
      },
    );
  }

  test(
    'a deployment profile opens password sign-in without device setup',
    () async {
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final runtime = TestServerRuntime()..passwordOnly = true;
      final storage = TestServerPreferences();
      final initial = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      const profile =
          '{"account_authority":"selection","account_deployment":"deployment"}';
      expect(
        await initial.saveServer(runtime.origin, utf8.encode(profile)),
        isTrue,
      );
      initial.dispose();
      final restored = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(restored.dispose);
      await restored.restoreServer();
      expect(restored.hasAccountProfile, isTrue);
      expect(await restored.changePassword({}), isFalse);
      messenger.setMockMethodCallHandler(platform, (call) async {
        if (call.method == 'cancel') return null;
        expect(call.method, 'signIn');
        expect(call.arguments['publicProfile'], profile);
        expect(call.arguments['connectionSha256'], runtime.digest);
        expect(call.arguments.containsKey('record'), isFalse);
        return identity;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      await restored.signIn({});
      expect(restored.id, id);
      expect(runtime.checks, everyElement(isNull));
      await restored.close();
      messenger.setMockMethodCallHandler(platform, (call) async {
        expect(call.method, 'resume');
        expect(call.arguments['connectionSha256'], runtime.digest);
        expect(call.arguments.keys, isNot(contains('password')));
        expect(call.arguments.keys, isNot(contains('resume')));
        return identity;
      });
      expect(await restored.restoreAccount({}), isTrue);
      expect(restored.id, id);
      messenger.setMockMethodCallHandler(platform, (call) async {
        if (call.method == 'cancel') return null;
        expect(call.method, 'changePassword');
        expect(call.arguments, {'attempt': restored.session});
        return true;
      });
      expect(await restored.changePassword({}), isTrue);
    },
  );

  test(
    'only a submitted ID is remembered for the same server configuration',
    () async {
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final runtime = TestServerRuntime()..passwordOnly = true;
      final storage = TestServerPreferences();
      final before = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      await before.saveServer(runtime.origin, utf8.encode('{}'));
      var prefill = '';
      var submit = true;
      messenger.setMockMethodCallHandler(platform, (call) async {
        expect(call.method, 'signIn');
        final fields = call.arguments as Map;
        expect(fields['initialAccount'], prefill);
        expect(fields.containsKey('password'), isFalse);
        if (!submit) return null;
        final complete = Completer<void>();
        await messenger.handlePlatformMessage(
          platform.name,
          const StandardMethodCodec().encodeMethodCall(
            MethodCall('accountSubmitted', {
              'attempt': fields['attempt'],
              'id': id,
            }),
          ),
          (_) => complete.complete(),
        );
        await complete.future;
        throw PlatformException(code: 'account_connection_failed');
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      await expectLater(before.signIn({}), throwsA(isA<PlatformException>()));
      expect(before.id, isNull);
      expect(
        await storage.getString('account.recent-id'),
        '${runtime.digest}:$id',
      );
      before.dispose();

      final reopened = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(reopened.dispose);
      await reopened.restoreServer();
      submit = false;
      prefill = id;
      await reopened.signIn({});
      runtime.digest = 'b' * 64;
      await reopened.saveServer(runtime.origin, utf8.encode('{}'));
      prefill = '';
      await reopened.signIn({});
    },
  );

  test(
    'session setup ignores a different server and late native read-back',
    () async {
      final runtime = TestServerRuntime()..passwordOnly = true;
      final storage = TestServerPreferences();
      final connection = AccountConnection(
        capabilities: const {
          ...testAccountCapabilities,
          AccountCapability.sessionUpgrade,
        },
        runtime: runtime,
        storage: storage,
      );
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      addTearDown(() {
        connection.dispose();
        messenger.setMockMethodCallHandler(platform, null);
      });
      final started = Completer<void>();
      final verified = Completer<bool>();
      var reads = 0;
      messenger.setMockMethodCallHandler(platform, (call) async {
        switch (call.method) {
          case 'canSetUpSession':
            return true;
          case 'signIn':
            return identity;
          case 'verifySavedSession':
            reads++;
            started.complete();
            return verified.future;
          case 'cancel':
            return null;
          default:
            fail('Unexpected ${call.method}');
        }
      });
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      await storage.setString('account.recent-id', '${runtime.digest}:$id');
      final replaced = (await AccountUpgrade.find(connection))!;
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      expect(replaced.canContinue, isFalse);
      final setup = (await AccountUpgrade.find(connection))!;
      runtime.digest = 'b' * 64;
      await connection.saveServer(runtime.origin, utf8.encode('{}'));
      expect(setup.canContinue, isFalse);
      await setup.defer();
      expect(
        await storage.getString(AccountChannel.upgradeDeferredKey),
        isNull,
      );
      expect(await connection.signIn({}), isTrue);
      expect(await setup.complete(connection.session!), isNull);
      expect(reads, 0);
      await connection.close();
      final second = (await AccountUpgrade.find(connection))!;
      expect(await connection.signIn({}), isTrue);
      final reading = second.complete(connection.session!);
      await started.future;
      await connection.close();
      expect(await connection.signIn({}), isTrue);
      verified.complete(true);
      expect(await reading, isNull);
      expect(
        await storage.getString(AccountChannel.upgradeCompleteKey),
        isNull,
      );
      expect(reads, 1);
    },
  );

  test('history keeps temporarily unsupported roles and clears only matching prefill', () async {
    final runtime = TestServerRuntime()..passwordOnly = true;
    final storage = TestServerPreferences();
    final connection = AccountConnection(
      capabilities: const {AccountCapability.ordinarySignIn},
      runtime: runtime,
      storage: storage,
    );
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    addTearDown(() {
      connection.dispose();
      messenger.setMockMethodCallHandler(platform, null);
    });
    messenger.setMockMethodCallHandler(
      platform,
      (call) async => call.method == 'signIn' ? identity : null,
    );
    final hidden = jsonEncode({
      'account': id,
      'origin': runtime.origin,
      'administrator': true,
      'digest': 'b' * 64,
      'profile': '{}',
    });
    await storage.setStringList('account.recent-logins', [hidden]);
    await connection.saveServer(runtime.origin, utf8.encode('{}'));
    expect(await connection.signIn({}), isTrue);
    expect((await connection.recentLogins()).single.administrator, isFalse);
    expect(await storage.getStringList('account.recent-logins'), hasLength(2));
    await connection.close();
    final otherHint = '${'b' * 64}:$id';
    await storage.setString('account.recent-id', otherHint);
    await connection.forget();
    expect(await storage.getStringList('account.recent-logins'), [hidden]);
    expect(await storage.getString('account.recent-id'), otherHint);
    await connection.saveServer(runtime.origin, utf8.encode('{}'));
    await storage.setString(
      'account.recent-id',
      '${runtime.digest}:attempt@example.test',
    );
    await connection.forget();
    expect(await storage.getString('account.recent-id'), isNull);
    expect(await storage.getStringList('account.recent-logins'), [hidden]);
  });

  test('a late password receipt cannot release a newer login', () async {
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final runtime = TestServerRuntime()..passwordOnly = true;
    final connection = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    addTearDown(connection.dispose);
    addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
    final replacement = Completer<bool>();
    final nextLogin = Completer<Object>();
    final started = Completer<void>();
    var first = true;
    messenger.setMockMethodCallHandler(platform, (call) async {
      if (call.method == 'changePassword') {
        started.complete();
        return replacement.future;
      }
      if (call.method == 'signIn') {
        if (!first) return nextLogin.future;
        first = false;
        return identity;
      }
      return null;
    });
    await connection.saveServer(runtime.origin, utf8.encode('{}'));
    expect(await connection.signIn({}), isTrue);
    final changing = connection.changePassword({});
    await started.future;
    await connection.close();
    final signingIn = connection.signIn({});
    replacement.complete(true);
    expect(await changing, isFalse);
    expect(connection.busy, isTrue);
    nextLogin.complete(identity);
    expect(await signingIn, isTrue);
    expect(connection.busy, isFalse);
  });

  test(
    'delayed result cannot restore a cancelled or ended account session',
    () async {
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final runtime = TestServerRuntime();
      final connection = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(connection.dispose);
      final requests = <MethodCall>[];
      var response = Completer<Map<String, Object>>();
      var opened = Completer<int>();
      messenger.setMockMethodCallHandler(platform, (call) async {
        requests.add(call);
        if (call.method == 'signIn') {
          expect(call.arguments['connectionSha256'], runtime.digest);
          expect(call.arguments['publicProfile'], '{}');
          if (!opened.isCompleted) {
            opened.complete(call.arguments['attempt'] as int);
          }
          return response.future;
        }
        if (call.method == 'checkSession' || call.method == 'signOut') {
          return sample;
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      await connection.signIn({});
      expect(requests, isEmpty);
      expect(
        await connection.saveServer(runtime.origin, utf8.encode('{}')),
        isTrue,
      );
      expect(connection.origin, runtime.origin);
      expect(connection.hasAccountProfile, isFalse);
      expect(connection.profileStatus, ServerStatus.saved);
      expect(runtime.checks, [null]);
      runtime.errorCode = 'server_probe_failed';
      await expectLater(
        connection.recheckConnection(),
        throwsA(isA<PlatformException>()),
      );
      expect(connection.profileStatus, ServerStatus.checkFailed);
      await connection.signIn({});
      expect(requests, isEmpty);
      runtime.errorCode = null;
      runtime.passwordOnly = true;
      expect(
        await connection.saveServer(runtime.origin, utf8.encode('{}')),
        isTrue,
      );
      expect(connection.origin, runtime.origin);
      final cancelled = connection.signIn({'id': 'Account ID'});
      final old = await opened.future;
      expect(connection.id, isNull);
      await connection.close();
      response.complete(identity);
      await cancelled;
      expect(connection.id, isNull);

      response = Completer();
      opened = Completer();
      final current = connection.signIn({'id': 'Account ID'});
      final active = await opened.future;
      response.complete(identity);
      await current;
      expect(connection.id, id);
      expect(await connection.checkSession(), isTrue);
      expect(requests.last.method, 'checkSession');
      Future<void> end(int token) async {
        final complete = Completer<void>();
        await messenger.handlePlatformMessage(
          platform.name,
          const StandardMethodCodec().encodeMethodCall(
            MethodCall('ended', token),
          ),
          (_) => complete.complete(),
        );
        await complete.future;
      }

      await end(old);
      expect(connection.id, id);
      await end(active);
      expect(connection.id, isNull);

      response = Completer();
      final reopened = connection.signIn({'id': 'Account ID'});
      response.complete(identity);
      await reopened;
      expect(connection.id, id);
      await connection.signOut();
      expect(connection.id, isNull);
      expect(requests.last.method, 'signOut');
      expect(connection.hasAccountProfile, isTrue);
      runtime.errorCode = null;
      expect(
        await connection.saveServer(runtime.origin, utf8.encode('{}')),
        isTrue,
      );
      expect(connection.origin, runtime.origin);
      expect(connection.hasAccountProfile, isTrue);
      runtime.digest = 'b' * 64;
      expect(
        await connection.saveServer(runtime.origin, utf8.encode('{}')),
        isTrue,
      );
      expect(requests.last.method, 'signOut');
      expect(connection.hasAccountProfile, isTrue);
      await connection.forget();
      expect(connection.origin, isNull);
      expect(connection.hasAccountProfile, isFalse);
    },
  );

  test(
    'a rejected address or failed write preserves the last verified selection',
    () async {
      final runtime = TestServerRuntime();
      final storage = TestServerPreferences();
      final first = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(first.dispose);
      final origin = runtime.origin;
      const credential = '{"profile":"verified"}';
      expect(await first.saveServer(origin, utf8.encode(credential)), isTrue);
      expect(first.profileStatus, ServerStatus.saved);
      await expectLater(
        first.saveServer('https://other.example', utf8.encode('{}')),
        throwsA(
          isA<PlatformException>().having(
            (error) => error.code,
            'code',
            'server_origin_mismatch',
          ),
        ),
      );
      storage.writeErrors.add(StateError('write failed'));
      await expectLater(
        first.saveServer(origin, utf8.encode('{}')),
        throwsA(isA<PlatformException>()),
      );
      expect(storage.profile, credential);
      expect(first.origin, origin);

      final restored = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(restored.dispose);
      await restored.restoreServer();
      expect(runtime.checks.last, isNull);
      expect(restored.origin, origin);
      expect(restored.profileStatus, ServerStatus.saved);
      expect(restored.id, isNull);
      expect(restored.hasAccountProfile, isFalse);
      expect(await restored.recheckConnection(), isTrue);
      expect(runtime.checks.last, origin);
      expect(restored.profileStatus, ServerStatus.checked);
      runtime.digest = 'b' * 64;
      await expectLater(restored.recheckConnection(), throwsFormatException);
      expect(restored.profileStatus, ServerStatus.checkFailed);
      expect(restored.origin, origin);
      expect(storage.profile, credential);
      await restored.forget();
      expect(restored.origin, isNull);
      expect(storage.profile, isNull);
    },
  );

  test(
    'closing waits for a saved profile and keeps its validated bytes',
    () async {
      final runtime = TestServerRuntime();
      final readyToWrite = Completer<void>();
      final write = Completer<void>();
      final storage = TestServerPreferences(
        beforeWrite: () {
          readyToWrite.complete();
          return write.future;
        },
      );
      final connection = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(connection.dispose);
      final input = utf8.encode('{"selection":"verified"}');
      final saving = connection.saveServer(runtime.origin, input);
      input.fillRange(0, input.length, 32);
      await readyToWrite.future;

      var closed = false;
      final closing = connection.close().then((_) => closed = true);
      expect(
        await connection.saveServer(runtime.origin, utf8.encode('{}')),
        isFalse,
      );
      expect(await connection.restoreServer(), isFalse);
      await connection.forget();
      expect(closed, isFalse);
      expect(connection.origin, isNull);
      write.complete();
      expect(await saving, isTrue);
      await closing;
      expect(connection.origin, runtime.origin);
      expect(connection.profileStatus, ServerStatus.saved);
      expect(storage.profile, '{"selection":"verified"}');
    },
  );
}
