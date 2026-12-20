import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/server_plugin_selection.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/server/profile_moderation.dart';
import 'package:ekdys_client/widgets/server/server_admin_dialog.dart';
import 'package:ekdys_client/widgets/server/server_registration_panel.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/server_connection.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const platform = MethodChannel('app.ekdys/account');
  const id = 'user:1234567890abcdef1234567890abcdef';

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
      'only requested logos run and foreground refresh cancels stale reads',
      () async {
        Map<String, Object?> package(String name, String digest) => {
          'name': name,
          'version': '0.1.1',
          'sha256': digest,
          'packageBytes': 1024,
          'hasLogo': true,
        };
        final selection = {
          'application': package('test.chat-ts', 'a' * 64),
          'extension': package('test.auto-reply', 'b' * 64),
        };
        final selected = ServerPluginSelection.parse(selection);
        final current = {...status, 'packageSelection': selection};
        respond = (action) async {
          expect(action, 'status');
          return current;
        };
        await management.service(ServerManagementAction.status);
        final app = management.pluginLogo(
          ServerPluginRole.application,
          selected.application!,
        )!;
        final extension = management.pluginLogo(
          ServerPluginRole.extension,
          selected.extension!,
        )!;
        expect(
          management.pluginLogo(
            ServerPluginRole.application,
            selected.application!,
          ),
          same(app),
        );
        final started = Completer<void>();
        final finish = Completer<void>();
        final requests = <Object>[];
        respond = (action) async {
          requests.add(action);
          if (action == 'status') return {...current, 'generation': 2};
          expect(action, {
            'plugin-logo': {
              'role': 'application',
              'sha256': 'a' * 64,
              'generation': 1,
            },
          });
          started.complete();
          await finish.future;
          return {'state': 'plugin_logo', 'sha256': 'a' * 64, 'png': null};
        };
        void observe() {}
        app.addListener(observe);
        await started.future;
        extension.addListener(observe);
        await Future<void>.delayed(Duration.zero);
        expect(connection.busy, isFalse);
        final refresh = management.service(ServerManagementAction.status);
        expect(connection.busy, isTrue);
        finish.complete();
        await refresh;
        await Future<void>.delayed(Duration.zero);
        expect(requests, hasLength(2));
        expect(requests.last, 'status');
        expect(
          management.pluginLogo(
            ServerPluginRole.application,
            selected.application!,
          ),
          isNot(same(app)),
        );
        app.removeListener(observe);
        extension.removeListener(observe);
      },
    );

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
        expect(find.text(s.accountManagementRechecking), findsOneWidget);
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

    Map<String, Object?> application(int n) => {
      'id': n.toString().padLeft(32, '0'),
      'mailbox': 'reader$n@example.test',
      'platform': null,
      'submitted': 1795431167,
    };
    Map<String, Object?> approvalPage(List<Object?> rows, {String? next}) => {
      'state': 'listed',
      'required': true,
      'applications': rows,
      'next': next,
    };

    testWidgets(
      'moderation read failures release the spinner and never replay a write',
      (tester) async {
        final s = ClientStrings.resolve(const Locale('en'));
        final requests = <String>[];
        respond = (action) async {
          final operation =
              ((action as Map)['profile-moderation'] as Map)['operation']
                  as String;
          requests.add(operation);
          if (operation == 'configure' || requests.length == 3) return {};
          return {
            'revision': 0,
            'avatar_review': false,
            'nickname_filter': false,
            'words': <String>[],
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
        final toggle = find.byKey(const ValueKey(Icons.portrait_outlined));
        await tester.tap(toggle);
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 500));
        expect(requests, ['policy', 'configure', 'policy']);
        expect(find.text(s.accountManagementRechecking), findsOneWidget);
        expect(toggle, findsNothing);
        expect(find.byType(LinearProgressIndicator), findsNothing);
        expect(find.text(s.retryModeration), findsOneWidget);
        await tester.tap(find.text(s.close));
        await tester.pumpAndSettle();
        expect(find.byType(AlertDialog), findsNothing);
        await tester.tap(find.text(s.retryModeration));
        await tester.pumpAndSettle();
        expect(requests, ['policy', 'configure', 'policy', 'policy']);
        expect(tester.widget<Switch>(toggle).value, isFalse);
      },
    );

    group('registration panel', () {
      final s = ClientStrings.resolve(const Locale('en'));
      Future<void> open(WidgetTester tester, ClientPage page) async {
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: SingleChildScrollView(
                child: RegistrationApprovals(
                  page: page,
                  strings: s,
                  connection: connection,
                  onOpen: (_) => fail('unexpected navigation'),
                ),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
      }

      testWidgets('unknown policy changes refresh before dismissal', (
        tester,
      ) async {
        final requests = <String>[];
        respond = (action) async {
          final job = (action as Map)['registration'] as Map;
          final op = job['operation'] as String;
          requests.add(op);
          if (op == 'require') return {};
          return {'state': 'configured', 'required': requests.length > 1};
        };
        await open(tester, ClientPage.serverRegistration);
        expect(requests, ['get-policy']);
        final toggle = find.byKey(
          const ValueKey('registration-approval-switch'),
        );
        await tester.ensureVisible(toggle);
        await tester.tap(toggle);
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 500));
        expect(find.text(s.accountManagementRechecking), findsOneWidget);
        expect(requests, ['get-policy', 'require', 'get-policy']);
        expect(tester.widget<Switch>(toggle).value, isTrue);
        expect(find.byType(LinearProgressIndicator), findsNothing);
        await tester.tap(find.text(s.close));
        await tester.pumpAndSettle();
        expect(requests, ['get-policy', 'require', 'get-policy']);
      });

      testWidgets('a second administrator deciding first retires the old row', (
        tester,
      ) async {
        final requests = <String>[];
        respond = (action) async {
          final job = (action as Map)['registration'] as Map;
          requests.add(job['operation'] as String);
          if (job['operation'] == 'decide') {
            return {
              'state': 'rejected',
              'code': 'registration_request_missing',
            };
          }
          return approvalPage(requests.length == 1 ? [application(1)] : []);
        };
        await open(tester, ClientPage.registrationApplications);
        expect(requests, ['list']);
        await tester.tap(find.byTooltip(s.registrationApprove));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 500));
        expect(requests, ['list', 'decide', 'list']);
        expect(find.byTooltip(s.registrationApprove), findsNothing);
        expect(find.text(s.registrationNoRequests), findsOneWidget);
        expect(find.text(s.registrationRequestMissing), findsOneWidget);
        expect(find.byType(AlertDialog), findsOneWidget);
        await tester.tap(find.text(s.close));
        await tester.pumpAndSettle();
        expect(management.pendingRegistrationCount, 0);
      });

      testWidgets(
        'failed automatic paging offers a read without repeating decisions',
        (tester) async {
          final entries = [for (var i = 1; i <= 8; i++) application(i)];
          final last = entries.last['id'] as String;
          final decisions = <String>[];
          final cursors = <String?>[];
          respond = (action) async {
            final job = (action as Map)['registration'] as Map;
            if (job['operation'] == 'decide') {
              decisions.add(job['id'] as String);
              return {'state': 'decided', 'id': job['id'], 'approved': true};
            }
            cursors.add(job['after'] as String?);
            if (cursors.length == 1) return approvalPage(entries, next: last);
            if (cursors.length == 2) return {};
            return approvalPage([application(9)]);
          };
          await open(tester, ClientPage.registrationApplications);
          for (final _ in entries) {
            await tester.tap(find.byTooltip(s.registrationApprove).first);
            await tester.pumpAndSettle();
          }
          expect(cursors, [null, last]);
          expect(find.text(s.registrationNoRequests), findsNothing);
          await tester.tap(find.text(s.retryManagement));
          await tester.pumpAndSettle();
          expect(cursors, [null, last, last]);
          expect(decisions, entries.map((e) => e['id']));
          expect(find.text('reader9@example.test'), findsOneWidget);
        },
      );
    });

    test(
      'approval pages enforce ordering and bind each decision to its request',
      () async {
        final entries = [for (var i = 1; i <= 8; i++) application(i)];
        final first = entries.first['id'] as String;
        final last = entries.last['id'] as String;
        respond = (_) async => approvalPage(entries, next: last);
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
          approvalPage([application(0)]),
          approvalPage([application(2), application(1)]),
          approvalPage([application(1), application(1)]),
          approvalPage([application(1)], next: first),
          approvalPage(entries, next: first),
          approvalPage([
            {...application(1), 'submitted': 8640000000001},
          ]),
          approvalPage([
            {...application(1), 'mailbox': 'a\n@example.test'},
          ]),
          approvalPage([
            {...application(1), 'platform': 'unknown'},
          ]),
        ]) {
          respond = (_) async => invalid;
          await expectLater(
            management.registrationPage(),
            throwsFormatException,
          );
        }
        respond = (_) async => approvalPage([application(1)]);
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
}
