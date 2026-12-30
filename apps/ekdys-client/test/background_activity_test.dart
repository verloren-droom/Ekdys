import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/platform/system_notifications.dart';
import 'package:ekdys_client/polling.dart';
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/server/server_announcements.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/server_connection.dart';

class _SyncBridge extends ClientBridge {
  bool eligible = true;
  Completer<void>? pending;
  int requests = 0;

  @override
  bool get canSync => eligible;
  @override
  bool get canSyncInTray => eligible;
  @override
  Future<void> syncWorkspace({
    required bool background,
    required bool Function() currentRound,
  }) async {
    if (!currentRound()) return;
    requests++;
    await pending?.future;
  }

  void changeEligibility(bool enabled) {
    eligible = enabled;
    notifyListeners();
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const desktop = MethodChannel('app.ekdys/desktop');
  const client = MethodChannel('app.ekdys/client');
  const account = MethodChannel('app.ekdys/account');

  setUp(() {
    messenger.setMockMethodCallHandler(
      desktop,
      (call) async => call.method == 'configure' ? true : null,
    );
  });
  tearDown(() {
    for (final channel in [desktop, account, client]) {
      messenger.setMockMethodCallHandler(channel, null);
    }
  });

  Future<AccountConnection> mountAnnouncements(
    WidgetTester tester, {
    required Future<void> Function() presence,
    required FutureOr<Map<String, Object>?> Function() notice,
  }) async {
    final runtime = TestServerRuntime()..passwordOnly = true;
    final connection = AccountConnection(
      runtime: runtime,
      capabilities: testAccountCapabilities,
      storage: TestServerPreferences(),
    );
    addTearDown(connection.dispose);
    messenger.setMockMethodCallHandler(account, (call) async {
      switch (call.method) {
        case 'signIn':
          return {
            'id': 'user:${'a' * 32}',
            'traffic': {'uploaded': 1, 'downloaded': 1, 'elapsedMicros': 1},
          };
        case 'workspace':
          await presence();
          return jsonEncode({
            'status': 'presence',
            'listing': {'visible': true, 'devices': []},
          });
        case 'announcement':
          return {'active': false, 'notice': await notice()};
        case 'cancel':
          return null;
        default:
          throw StateError(call.method);
      }
    });
    await connection.saveServer(runtime.origin, utf8.encode('{}'));
    expect(await connection.signIn({}), isTrue);
    await tester.pump(Duration.zero);
    await tester.pumpWidget(
      ServerAnnouncements(
        connection: connection,
        navigator: GlobalKey<NavigatorState>(),
        strings: ClientStrings.resolve(const Locale('en')),
        notifications: SystemNotifications(),
        child: const SizedBox(),
      ),
    );
    await tester.pumpAndSettle();
    return connection;
  }

  testWidgets(
    'automatic presence and announcements do not rebuild the account',
    (tester) async {
      var presence = 0;
      var announcements = 0;
      var allowed = true;
      messenger.setMockMethodCallHandler(client, (call) async => allowed);
      final connection = await mountAnnouncements(
        tester,
        presence: () async => presence++,
        notice: () {
          announcements++;
          return null;
        },
      );
      final change = tester.binding.handleAppLifecycleStateChanged;
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.hidden);
      await tester.pump(Duration.zero);
      final before = (presence, announcements);
      var changes = 0;
      connection.addListener(() => changes++);
      await tester.pump(const Duration(minutes: 10));
      expect(presence - before.$1, 15);
      expect(announcements - before.$2, 10);
      expect(changes, 0);
      allowed = false;
      await tester.pump(const Duration(minutes: 5));
      expect(announcements - before.$2, 10);
      expect(connection.pendingAutomation, isNull);
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.resumed);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'queued announcements recheck permission and honor native delivery',
    (tester) async {
      var allowed = true, notified = false;
      var reads = 0, posts = 0;
      Completer<void>? release;
      messenger.setMockMethodCallHandler(client, (call) async {
        if (call.method == 'wasTrayAnnouncementNotified') return notified;
        if (call.method == 'showClientNotification') posts++;
        return allowed;
      });
      final connection = await mountAnnouncements(
        tester,
        presence: () async => release?.future,
        notice: () {
          reads++;
          if (!notified) return null;
          return {
            'id': 'b' * 32,
            'style': 'toast',
            'title': 'Notice',
            'publishedAt': 1795431167000,
            'text': 'Already delivered',
          };
        },
      );
      final change = tester.binding.handleAppLifecycleStateChanged;
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.hidden);
      await tester.pump(const Duration(seconds: 59));
      release = Completer<void>();
      final discovery = connection.devices.refresh();
      await tester.pump(const Duration(seconds: 1));
      expect(connection.devices.syncing, isTrue);
      expect(reads, 1);
      allowed = false;
      release.complete();
      await discovery;
      await tester.pump(const Duration(minutes: 2));
      expect(reads, 1);
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.resumed);
      await tester.pumpAndSettle();
      expect(reads, 2);
      allowed = true;
      notified = true;
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.hidden);
      await tester.pump(const Duration(minutes: 5));
      expect(reads, 3);
      expect(posts, 0);
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.resumed);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('empty announcement reads survive rapid hide and resume', (
    tester,
  ) async {
    var reads = 0;
    Completer<Map<String, Object>?>? reply;
    messenger.setMockMethodCallHandler(client, (call) async => true);
    await mountAnnouncements(
      tester,
      presence: () async {},
      notice: () {
        reads++;
        return reply?.future;
      },
    );
    final change = tester.binding.handleAppLifecycleStateChanged;
    Future<void> switchWindows() async {
      for (var i = 0; i < 5; i++) {
        change(AppLifecycleState.inactive);
        change(AppLifecycleState.hidden);
        await tester.pump(const Duration(seconds: 1));
        change(AppLifecycleState.inactive);
        change(AppLifecycleState.resumed);
        await tester.pump(const Duration(seconds: 1));
      }
    }

    await switchWindows();
    expect(reads, 1);
    reply = Completer<Map<String, Object>?>();
    await tester.pump(const Duration(seconds: 20));
    expect(reads, 2);
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.hidden);
    reply.complete(null);
    await tester.pump(const Duration(minutes: 1));
    expect(reads, 3);
    await switchWindows();
    expect(reads, 3);
    await tester.pump(const Duration(seconds: 20));
    expect(reads, 4);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('failed background posting pauses until foreground delivery', (
    tester,
  ) async {
    var reads = 0, posts = 0;
    messenger.setMockMethodCallHandler(client, (call) async {
      if (call.method == 'showClientNotification') posts++;
      return call.method == 'canPostClientNotification';
    });
    await mountAnnouncements(
      tester,
      presence: () async {},
      notice: () {
        if (++reads == 1) return null;
        return {
          'id': 'a' * 32,
          'style': 'toast',
          'title': 'Notice',
          'publishedAt': 1795431167000,
          'text': 'Waiting for presentation',
        };
      },
    );
    final change = tester.binding.handleAppLifecycleStateChanged;
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.hidden);
    await tester.pump(const Duration(minutes: 5));
    expect((reads, posts), (2, 1));
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect((reads, posts), (3, 1));
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets(
    'saved sync intervals replan one active timer and resume automatically',
    (tester) async {
      final bridge = _SyncBridge();
      final settings = PresentationPreferences();
      addTearDown(settings.dispose);
      await settings.savePolling(
        PollingSettings({
          PollPeriod.workspaceForeground: 20,
          PollPeriod.workspaceBackground: 25,
        }),
      );
      await tester.pumpWidget(
        EkdysClient(bridge: bridge, preferences: settings),
      );
      await tester.pumpAndSettle();
      await tester.pump(const Duration(seconds: 15));
      expect(bridge.requests, 0);
      await settings.savePolling(
        PollingSettings({
          PollPeriod.workspaceForeground: 5,
          PollPeriod.workspaceBackground: 10,
        }),
      );
      await tester.pump(Duration.zero);
      expect(bridge.requests, 1);
      await tester.pump(const Duration(seconds: 4));
      expect(bridge.requests, 1);
      await tester.pump(const Duration(seconds: 1));
      expect(bridge.requests, 2);
      final change = tester.binding.handleAppLifecycleStateChanged;
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.hidden);
      await tester.pump(const Duration(seconds: 10));
      expect(bridge.requests, 3);
      await settings.savePolling(PollingSettings());
      await tester.pump(const Duration(seconds: 29));
      expect(bridge.requests, 3);
      await tester.pump(const Duration(seconds: 1));
      expect(bridge.requests, 4);
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.resumed);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('focus changes never accelerate foreground sync', (tester) async {
    final bridge = _SyncBridge();
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final change = tester.binding.handleAppLifecycleStateChanged;
    for (var i = 0; i < 5; i++) {
      change(AppLifecycleState.inactive);
      await tester.pump(const Duration(seconds: 1));
      change(AppLifecycleState.resumed);
      await tester.pump(const Duration(seconds: 1));
    }
    expect(bridge.requests, 0);
    await tester.pump(const Duration(seconds: 2));
    expect(bridge.requests, 1);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('tray cadence survives hide and skips a fresh resume read', (
    tester,
  ) async {
    final bridge = _SyncBridge();
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final change = tester.binding.handleAppLifecycleStateChanged;
    change(AppLifecycleState.inactive);
    await tester.pump(const Duration(seconds: 25));
    change(AppLifecycleState.hidden);
    await tester.pump(const Duration(seconds: 5));
    expect(bridge.requests, 1);
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.resumed);
    await tester.pump(const Duration(seconds: 1));
    expect(bridge.requests, 1);
    await tester.pump(const Duration(seconds: 11));
    expect(bridge.requests, 2);
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.hidden);
    await tester.pump(const Duration(seconds: 20));
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.resumed);
    await tester.pump(const Duration(seconds: 1));
    expect(bridge.requests, 3);
    bridge.changeEligibility(false);
    await tester.pump(const Duration(hours: 1));
    expect(bridge.requests, 3);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('a focus cycle preserves the idle gap after a busy round', (
    tester,
  ) async {
    final bridge = _SyncBridge()..pending = Completer<void>();
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 12));
    expect(bridge.requests, 1);
    await tester.pump(const Duration(seconds: 10));
    bridge.pending!.complete();
    await tester.pump();
    final change = tester.binding.handleAppLifecycleStateChanged;
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.hidden);
    await tester.pump(const Duration(seconds: 2));
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.resumed);
    await tester.pump(const Duration(seconds: 7));
    expect(bridge.requests, 1);
    await tester.pump(const Duration(seconds: 2));
    expect(bridge.requests, 2);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  Future<ClientBridge> mountReviews(
    WidgetTester tester, {
    PresentationPreferences? preferences,
    required FutureOr<int> Function() registrations,
    required FutureOr<List<String>> Function() avatars,
    FutureOr<Map<String, Object>?> Function(String kind)? intercept,
    Future<void> Function()? presence,
  }) async {
    final runtime = TestServerRuntime()
      ..passwordOnly = true
      ..administrator = true;
    final storage = TestServerPreferences();
    await storage.setString(
      'server.public-profile',
      jsonEncode({
        'origin': runtime.origin,
        'account_role': 'administrator',
        'account_authority': '1' * 64,
        'account_deployment': '2' * 64,
      }),
    );
    await storage.setBool('device.discovery.hidden', true);
    messenger.setMockMethodCallHandler(account, (call) async {
      if (call.method == 'resumeAdministrator') {
        return {
          'id': 'user:${'a' * 32}',
          'role': 'administrator',
          'status': {
            'state': 'stopped',
            'generation': 1,
            'plugins': null,
            'packageSelection': null,
            'resources': null,
            'registrationApprovals': true,
            'userDirectory': true,
          },
        };
      }
      if (call.method == 'workspace') {
        await presence?.call();
        return jsonEncode({
          'status': 'presence',
          'listing': {'visible': false, 'devices': []},
        });
      }
      if (call.method != 'manageAdministrator') return null;
      final action = call.arguments['action'] as Map;
      if (intercept != null) {
        final reply = await intercept(action.keys.single as String);
        if (reply != null) return reply;
      }
      if (action.containsKey('registration')) {
        return {'state': 'pending-count', 'pending': await registrations()};
      }
      return {'submissions': await avatars()};
    });
    final bridge = ClientBridge(connection: runtime);
    await tester.pumpWidget(
      EkdysClient(
        bridge: bridge,
        preferences: preferences,
        accountCapabilities: testAccountCapabilities,
        accountStorage: storage,
      ),
    );
    await tester.pumpAndSettle();
    await tester.pump(Duration.zero);
    return bridge;
  }

  testWidgets(
    'review edits preserve failed attempts and change the hidden timer in place',
    (tester) async {
      final settings = PresentationPreferences();
      addTearDown(settings.dispose);
      messenger.setMockMethodCallHandler(client, (call) async => true);
      var registrations = 0, avatars = 0;
      await mountReviews(
        tester,
        preferences: settings,
        registrations: () {
          if (++registrations == 2) {
            throw PlatformException(code: 'account_management_timeout');
          }
          return 0;
        },
        avatars: () {
          avatars++;
          return [];
        },
      );
      await tester.pump(const Duration(seconds: 30));
      expect(
        tester.takeException(),
        isA<StateError>().having(
          (error) => error.message,
          'diagnostic',
          'registration_poll_failed',
        ),
      );
      await settings.savePolling(
        PollingSettings({
          PollPeriod.approvalForeground: 5,
          PollPeriod.approvalBackground: 10,
        }),
      );
      await tester.pump(const Duration(seconds: 5));
      expect((registrations, avatars), (2, 3));
      await tester.pump(const Duration(seconds: 5));
      expect((registrations, avatars), (3, 4));
      final change = tester.binding.handleAppLifecycleStateChanged;
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.hidden);
      await tester.pump(const Duration(seconds: 9));
      expect((registrations, avatars), (3, 4));
      await tester.pump(const Duration(seconds: 1));
      expect((registrations, avatars), (4, 5));
      await settings.savePolling(PollingSettings());
      await tester.pump(const Duration(seconds: 59));
      expect((registrations, avatars), (4, 5));
      await tester.pump(const Duration(seconds: 1));
      expect((registrations, avatars), (5, 6));
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.resumed);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('longer intervals defer unissued reads even mid-round', (
    tester,
  ) async {
    final settings = PresentationPreferences();
    addTearDown(settings.dispose);
    await settings.savePolling(
      PollingSettings({PollPeriod.approvalForeground: 5}),
    );
    var registrations = 0, avatars = 0;
    final pending = Completer<int>();
    await mountReviews(
      tester,
      preferences: settings,
      registrations: () => ++registrations == 2 ? pending.future : 0,
      avatars: () {
        avatars++;
        return [];
      },
    );
    await tester.pump(const Duration(seconds: 5));
    expect((registrations, avatars), (2, 1));
    await settings.savePolling(
      PollingSettings({PollPeriod.approvalForeground: 60}),
    );
    pending.complete(0);
    await tester.pump(const Duration(seconds: 54));
    expect((registrations, avatars), (2, 1));
    await tester.pump(const Duration(seconds: 1));
    expect((registrations, avatars), (2, 2));
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets(
    'one admin quota survives visibility and interval edits without starving a review',
    (tester) async {
      final settings = PresentationPreferences();
      addTearDown(settings.dispose);
      final pending = Completer<Map<String, Object>?>();
      final reads = <String>[];
      const limited = {
        'state': 'rejected',
        'code': 'management_rate_limited',
        'retryAfterMs': 12000,
      };
      messenger.setMockMethodCallHandler(client, (call) async => true);
      final bridge = await mountReviews(
        tester,
        preferences: settings,
        registrations: () => 0,
        avatars: () => [],
        intercept: (kind) {
          reads.add(kind);
          return switch (reads.length) {
            2 => pending.future,
            4 => limited,
            _ => null,
          };
        },
      );
      const registration = 'registration', avatar = 'profile-moderation';
      expect(reads, [registration, avatar]);
      final change = tester.binding.handleAppLifecycleStateChanged;
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.hidden);
      pending.complete(limited);
      await tester.pump();
      await settings.savePolling(
        PollingSettings({
          PollPeriod.approvalForeground: 1,
          PollPeriod.approvalBackground: 2,
        }),
      );
      await tester.pump(const Duration(seconds: 5));
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.resumed);
      await tester.pump(const Duration(seconds: 6));
      expect(reads, [registration, avatar]);
      await expectLater(
        bridge.account!.management!.logs(background: true),
        throwsA(
          isA<AccountFailure>().having(
            (e) => e.code,
            'code',
            'management_rate_limited',
          ),
        ),
      );
      expect(reads, [registration, avatar]);
      await tester.pump(const Duration(seconds: 1));
      expect(reads, [registration, avatar, avatar, registration]);
      await tester.pump(const Duration(seconds: 11));
      expect(reads, hasLength(4));
      await tester.pump(const Duration(seconds: 1));
      expect(reads, [
        registration,
        avatar,
        avatar,
        registration,
        registration,
        avatar,
      ]);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('a slow first approval read keeps both checks on one cadence', (
    tester,
  ) async {
    final first = Completer<int>();
    final reads = <String>[];
    await mountReviews(
      tester,
      registrations: () {
        reads.add('registration');
        return first.future;
      },
      avatars: () {
        reads.add('avatarReview');
        return [];
      },
    );
    expect(reads, ['registration']);
    await tester.pump(const Duration(seconds: 3));
    first.complete(0);
    await tester.pump();
    expect(reads, ['registration', 'avatarReview']);
    reads.clear();
    await tester.pump(const Duration(seconds: 27));
    expect(reads, ['registration', 'avatarReview']);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets(
    'an overrun rests the whole approval round without replaying it',
    (tester) async {
      final registration = Completer<int>();
      final avatar = Completer<List<String>>();
      final reads = <String>[];
      await mountReviews(
        tester,
        registrations: () {
          reads.add('registration');
          return registration.future;
        },
        avatars: () {
          reads.add('avatar');
          return avatar.future;
        },
      );
      await tester.pump(const Duration(seconds: 16));
      registration.complete(0);
      await tester.pump();
      await tester.pump(const Duration(seconds: 16));
      avatar.complete([]);
      await tester.pump();
      expect(reads, ['registration', 'avatar']);
      reads.clear();
      await tester.pump(const Duration(seconds: 29));
      expect(reads, isEmpty);
      await tester.pump(const Duration(seconds: 1));
      expect(reads, ['registration', 'avatar']);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'approval failures retain counts and back off only the failing category',
    (tester) async {
      var registrations = 0, avatars = 0;
      var fail = false;
      final bridge = await mountReviews(
        tester,
        registrations: () {
          registrations++;
          if (fail) {
            throw PlatformException(
              code: 'account_management_timeout',
              message: 'private path',
            );
          }
          return 1;
        },
        avatars: () {
          avatars++;
          return [];
        },
      );
      final diagnostic = isA<StateError>().having(
        (error) => error.message,
        'diagnostic',
        'registration_poll_failed',
      );
      const interval = Duration(seconds: 30);
      fail = true;
      await tester.pump(interval);
      expect(tester.takeException(), diagnostic);
      expect(bridge.account!.management!.pendingRegistrationCount, 1);
      await tester.pump(interval);
      expect((registrations, avatars), (2, 3));
      await tester.pump(interval);
      expect((registrations, avatars), (3, 4));
      expect(tester.takeException(), isNull);
      fail = false;
      await tester.pump(interval * 2);
      expect((registrations, avatars), (3, 6));
      await tester.pump(interval);
      expect((registrations, avatars), (4, 7));
      fail = true;
      await tester.pump(interval);
      expect((registrations, avatars), (5, 8));
      expect(tester.takeException(), diagnostic);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'paused administrators do not check permissions or wake for reviews',
    (tester) async {
      var requests = 0, permissions = 0;
      messenger.setMockMethodCallHandler(client, (call) async {
        if (call.method == 'canPostClientNotification') permissions++;
        return true;
      });
      await mountReviews(
        tester,
        registrations: () {
          requests++;
          return 0;
        },
        avatars: () {
          requests++;
          return [];
        },
      );
      final change = tester.binding.handleAppLifecycleStateChanged;
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.hidden);
      change(AppLifecycleState.paused);
      await tester.pump(const Duration(hours: 1));
      expect((requests, permissions), (2, 0));
      change(AppLifecycleState.hidden);
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.resumed);
      await tester.pumpAndSettle();
      expect((requests, permissions), (4, 0));
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  for (final stage in ['notificationPermission', 'showClientNotification']) {
    testWidgets('reviews survive a login change during $stage', (tester) async {
      final release = Completer<void>();
      final calls = <String>[];
      final permissions = <bool>[];
      messenger.setMockMethodCallHandler(client, (call) async {
        if (call.method == 'showClientNotification') {
          calls.add('post ${(call.arguments as List).first}');
        } else if (call.method == 'clearClientNotification') {
          calls.add('clear ${call.arguments}');
        } else if (call.method == 'notificationPermission') {
          permissions.add(call.arguments as bool);
        }
        if (call.method == stage) await release.future;
        return true;
      });
      final bridge = await mountReviews(
        tester,
        registrations: () => 1,
        avatars: () => ['a' * 32],
      );
      final waitingForPermission = stage == 'notificationPermission';
      const posts = ['post registration', 'post avatarReview'];
      expect(calls, waitingForPermission ? isEmpty : equals(posts));
      if (waitingForPermission) expect(permissions, [true]);
      calls.clear();
      final connection = bridge.account!;
      final session = connection.session;
      await connection.close();
      expect(await connection.restoreAccount({}), isTrue);
      await tester.pumpAndSettle();
      expect(connection.session, isNot(session));
      expect(connection.management?.pendingCount, 2);
      expect(
        calls,
        unorderedEquals(['clear registration', 'clear avatarReview']),
      );
      calls.clear();
      release.complete();
      await tester.pumpAndSettle();
      expect(calls, unorderedEquals(posts));
      if (waitingForPermission) expect(permissions, [true, false]);
      await tester.pumpWidget(const SizedBox.shrink());
    });
  }

  testWidgets(
    'reviews received during sign-out confirmation survive cancellation',
    (tester) async {
      final reply = Completer<int>();
      final posts = <String>[];
      messenger.setMockMethodCallHandler(client, (call) async {
        if (call.method == 'showClientNotification') {
          posts.add((call.arguments as List).first as String);
        }
        return true;
      });
      final bridge = await mountReviews(
        tester,
        registrations: () => reply.future,
        avatars: () => [],
      );
      final (user, digest) = bridge.account!.authenticatedAccount!;
      unawaited(
        messenger.handlePlatformMessage(
          desktop.name,
          const StandardMethodCodec().encodeMethodCall(
            MethodCall('restoreAction', [
              'signOut',
              [user, digest],
            ]),
          ),
          (_) {},
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text(user), findsOneWidget);
      reply.complete(1);
      await tester.pumpAndSettle();
      expect(posts, isEmpty);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(posts, ['registration']);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'a hidden permission reply is rechecked after losing the account channel',
    (tester) async {
      final permission = Completer<bool>();
      Completer<void>? presence;
      var attempts = 0, registrations = 0;
      messenger.setMockMethodCallHandler(client, (call) async {
        if (call.method == 'canPostClientNotification' &&
            call.arguments == 'registration' &&
            ++attempts == 1) {
          return permission.future;
        }
        return false;
      });
      final bridge = await mountReviews(
        tester,
        registrations: () {
          registrations++;
          return 0;
        },
        avatars: () => [],
        presence: () async => presence?.future,
      );
      final change = tester.binding.handleAppLifecycleStateChanged;
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.hidden);
      await tester.pump(const Duration(minutes: 1));
      expect(attempts, 1);
      presence = Completer<void>();
      final reading = bridge.account!.devices.refresh();
      await tester.pump();
      permission.complete(true);
      await tester.pump();
      expect((attempts, registrations), (1, 1));
      presence.complete();
      await reading;
      await tester.pump(const Duration(minutes: 10));
      expect((attempts, registrations), (2, 1));
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.resumed);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('hidden reviews only query deliverable notification categories', (
    tester,
  ) async {
    final allowed = <String>{};
    final posts = <String>[];
    var permissions = 0;
    messenger.setMockMethodCallHandler(client, (call) async {
      if (call.method == 'canPostClientNotification') {
        return allowed.contains(call.arguments);
      }
      if (call.method == 'notificationPermission') permissions++;
      if (call.method == 'showClientNotification') {
        posts.add((call.arguments as List).first as String);
      }
      return true;
    });
    var pending = 0;
    Completer<void>? discoveryReply;
    final reads = <String>[];
    final change = tester.binding.handleAppLifecycleStateChanged;
    final bridge = await mountReviews(
      tester,
      registrations: () {
        reads.add('registration');
        return pending;
      },
      avatars: () {
        reads.add('avatarReview');
        return [];
      },
      presence: () async => discoveryReply?.future,
    );
    expect(reads, ['registration', 'avatarReview']);
    reads.clear();
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.hidden);
    await tester.pump(const Duration(minutes: 10));
    expect(reads, isEmpty);
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.resumed);
    await tester.pump(Duration.zero);
    expect(reads, ['registration', 'avatarReview']);
    reads.clear();
    for (var i = 0; i < 5; i++) {
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.hidden);
      await tester.pump(const Duration(seconds: 1));
      change(AppLifecycleState.inactive);
      change(AppLifecycleState.resumed);
      await tester.pump();
    }
    expect(reads, isEmpty);
    allowed.add('registration');
    pending = 1;
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.hidden);
    await tester.pump(const Duration(minutes: 1));
    expect(reads, ['registration']);
    expect(posts, ['registration']);
    expect(permissions, 0);
    // A discovery reply holds the channel across the next review deadline.
    await tester.pump(const Duration(seconds: 53));
    discoveryReply = Completer<void>();
    final discovery = bridge.account!.devices.refresh();
    await tester.pump(const Duration(seconds: 4));
    allowed.clear();
    discoveryReply.complete();
    await discovery;
    await tester.pump(const Duration(minutes: 2));
    expect(reads, ['registration']);
    change(AppLifecycleState.inactive);
    change(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(posts, ['registration']);
    await tester.pumpWidget(const SizedBox.shrink());
  });
}
