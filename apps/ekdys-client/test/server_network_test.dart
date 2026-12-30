import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/network_policy.dart';
import 'package:ekdys_client/bridge/server_limits.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:ekdys_client/widgets/server/server_management_panel.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';
import 'support/server_connection.dart';
import 'support/widget_screenshots.dart';

void main() {
  ScreenshotTestBinding();
  test('merge independent edits and keep conflicting limits as a pair', () {
    NetworkRules rules(String allow, String deny, int? total, int perIp) =>
        NetworkRules(
          allow: [allow],
          deny: [deny],
          limits: (total: total, perIp: perIp),
        );
    final before = rules('192.0.2.1', '192.0.2.2', 80, 8);
    final mine = rules('192.0.2.3', '192.0.2.2', null, 128);
    final current = rules('192.0.2.1', '192.0.2.4', 30, 3);
    final merged = reviewNetworkChanges(before, mine, current);
    expect(merged.conflicts, {NetworkField.limits});
    for (final choice in [merged.current, merged.edited]) {
      expect(choice.allow, mine.allow);
      expect(choice.deny, current.deny);
      expect(() => choice.deny.clear(), throwsUnsupportedError);
    }
    expect(merged.current.limits, current.limits);
    expect(merged.edited.limits, mine.limits);
    expect(reviewNetworkChanges(before, mine, mine).conflicts, isEmpty);
    expect(
      reviewNetworkChanges(before, before, mine).current.matches(mine),
      isTrue,
    );
    expect(
      reviewNetworkChanges(before, mine, before).current.matches(mine),
      isTrue,
    );
    final rival = rules('192.0.2.5', '192.0.2.6', 50, 4);
    final both = reviewNetworkChanges(before, merged.edited, rival);
    expect(both.conflicts, NetworkField.values.toSet());
    expect(both.current.matches(rival), isTrue);
    expect(both.edited.matches(merged.edited), isTrue);
  });
  test('receipts bind rules to the same deployment and adjacent revision', () {
    ServerNetworkPolicy policy(
      int revision, {
      String scope = 'a',
      int perIp = 6,
    }) => ServerNetworkPolicy.parse({
      'scope': scope * 64,
      'revision': revision,
      'rules': {
        'allow': [],
        'deny': [],
        'maxConnections': null,
        'maxPerIp': perIp,
      },
    });
    final draft = policy(11);
    expect(policy(11).confirms(draft), isTrue);
    expect(policy(12).confirms(draft), isTrue);
    expect(policy(10).confirms(draft), isFalse);
    expect(policy(13).confirms(draft), isFalse);
    expect(policy(12, scope: 'b').confirms(draft), isFalse);
    expect(policy(12, perIp: 7).confirms(draft), isFalse);
    expect(() => policy(1 << 32), throwsFormatException);
    expect(() => policy(-1), throwsFormatException);
  });
  test(
    'connection limits reject overflow and preserve canonical decimal input',
    () {
      for (final input in [
        '',
        '0',
        '01',
        ' 1',
        '+1',
        '-1',
        '1.0',
        '1e2',
        '4294967296',
        '42949672951',
      ]) {
        expect(parseServerLimit(input), isNull, reason: input);
      }
      for (final value in [1, 8, 9, 256, 4294967295]) {
        expect(parseServerLimit('$value'), value);
      }
      bool valid(Object? total, Object? perIp) {
        try {
          ServerNetworkPolicy.parse({
            'scope': 'a' * 64,
            'revision': 1,
            'rules': {
              'allow': [],
              'deny': [],
              'maxConnections': total,
              'maxPerIp': perIp,
            },
          });
          return true;
        } on FormatException {
          return false;
        }
      }

      expect(valid(null, 4294967295), isTrue);
      expect(valid(4294967295, 4294967295), isTrue);
      expect(valid(4294967296, 1), isFalse);
      expect(valid(512, 513), isFalse);
      expect(valid(null, 0), isFalse);
      expect(valid(1.0, 1), isFalse);
      expect(valid(null, true), isFalse);
    },
  );
  test('canonical IPv4 rules and private details reject invalid receipts', () {
    expect(canonicalServerNetwork('192.0.2.0/24'), '192.0.2.0/24');
    expect(canonicalServerNetwork('192.0.2.1/32'), '192.0.2.1');
    expect(canonicalServerNetwork('0.0.0.0/0'), '0.0.0.0/0');
    for (final invalid in [
      '::1',
      '192.0.2.1/24',
      '1.2.3.4/01',
      '1.2.3.4/33',
      '01.2.3.4',
      'example.test',
    ]) {
      expect(canonicalServerNetwork(invalid), isNull);
    }
    const details = {
      'id': 'test',
      'email': 'user@example.test',
      'enabled': true,
      'registeredDevices': 1,
      'connections': null,
    };
    expect(validUserDetails(details, 'test'), isTrue);
    expect(
      validUserDetails({
        ...details,
        'connections': ['192.0.2.1/24'],
      }, 'test'),
      isFalse,
    );
    expect(validUserDetails(details, 'another'), isFalse);
  });
  testWidgets(
    'administrator edits network admission and inspects a single user',
    (tester) async {
      final runtime = TestServerRuntime()
        ..passwordOnly = true
        ..administrator = true;
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(account.dispose);
      final s = ClientStrings.resolve(const Locale('zh'));
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      const channel = MethodChannel('app.ekdys/account');
      const user = 'user:4cc876adf499331b9f2bdf58c994ab12';
      const deletedUser = 'user:5cc876adf499331b9f2bdf58c994ab12';
      final status = {
        'state': 'ready',
        'generation': 1,
        'plugins': {
          'application': {
            'id': 'dev.test.server',
            'state': 'enabled',
            'administration': false,
          },
        },
        'packageSelection': null,
        'resources': null,
        'userDirectory': true,
      };
      var directoryReads = 0, policyReads = 0, detailReads = 0;
      var revision = 2;
      var rules = <String, Object?>{
        'allow': ['192.0.2.0/24'],
        'deny': ['192.0.2.42'],
        'maxConnections': 8,
        'maxPerIp': 4,
      };
      var stale = false;
      var uncertain = false;
      var failRead = false;
      var writes = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'signInAdministrator') {
          return {
            'id': 'user:abcdef0123456789abcdef0123456789',
            'role': 'administrator',
            'status': status,
          };
        }
        if (call.method != 'manageAdministrator') return null;
        final action = call.arguments['action'];
        if (action == 'status') return status;
        if (action case {'network-policy': final Map policy}) {
          if (policy['operation'] == 'set') {
            writes++;
            expect(policy['scope'], 'a' * 64);
            expect(policy['revision'], revision);
            if (stale) {
              rules = {
                ...rules,
                'deny': ['192.0.2.66'],
                'maxPerIp': 128,
              };
              revision++;
              return {'state': 'rejected', 'code': 'network_policy_changed'};
            }
            rules = Map.from(policy['rules']);
            revision++;
            if (uncertain) {
              throw PlatformException(code: 'account_management_unknown');
            }
          } else if (failRead) {
            throw PlatformException(code: 'account_management_timeout');
          }
          return {'scope': 'a' * 64, 'revision': revision, 'rules': rules};
        }
        if (action case {'profile-moderation': {'operation': 'policy'}}) {
          policyReads++;
          return {
            'scope': 'a' * 64,
            'revision': 0,
            'avatar_review': false,
            'nickname_filter': true,
            'words': <String>[],
          };
        }
        if (action case {'users': _}) {
          directoryReads++;
          return {
            'state': 'listed',
            'next': null,
            'users': [
              {'id': user, 'enabled': true},
              {'id': deletedUser, 'status': 'deleted'},
            ],
          };
        }
        if (action case {'user-details': {'user': deletedUser}}) {
          return {'id': deletedUser, 'status': 'deleted'};
        }
        if (action case {'user-details': {'user': user}}) {
          detailReads++;
          return {
            'id': user,
            'enabled': true,
            'registeredDevices': 2,
            'email': 'lin@example.test',
            'connections': {
              'count': 2,
              'addresses': ['192.0.2.17', '198.51.100.28'],
            },
          };
        }
        throw StateError('unexpected action');
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await account.saveServer(runtime.origin, Uint8List.fromList([123, 125]));
      expect(await account.signIn(s.signInLabels), isTrue);
      await loadScreenshotFonts(tester);
      final root = GlobalKey();
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(900, 760);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      var page = ClientPage.serverManagement;
      await tester.pumpWidget(
        RepaintBoundary(
          key: root,
          child: MaterialApp(
            debugShowCheckedModeBanner: false,
            theme: clientTheme(
              Brightness.light,
              screenshotDirectory.isEmpty
                  ? ThemeDocument.standard
                  : ThemeDocument.read({
                      'name': 'Preview',
                      'fontFamily': 'Preview',
                    }),
            ),
            home: StatefulBuilder(
              builder: (context, setState) {
                void open(ClientPage next) => setState(() => page = next);
                return Scaffold(
                  body: Column(
                    children: [
                      PageHeader(
                        page: page,
                        strings: s,
                        onOpen: open,
                        padding: const EdgeInsets.all(12),
                      ),
                      Expanded(
                        child: ServerManagementPanel(
                          key: ValueKey(page),
                          connection: account,
                          strings: s,
                          page: page,
                          onOpen: open,
                        ),
                      ),
                    ],
                  ),
                );
              },
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      Future<void> tap(Finder target) async {
        await tester.ensureVisible(target);
        await tester.pumpAndSettle();
        await tester.tap(target);
        await tester.pumpAndSettle();
      }

      Finder button(String label) => find.widgetWithText(FilledButton, label);
      await tap(find.text(s.serverNetworkPolicy));
      final hint = s.serverNetworkHint(maxServerNetworks);
      expect(find.text(hint), findsNothing);
      await tap(find.byTooltip(hint));
      expect(find.text(hint), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(find.text(hint), findsNothing);
      expect(tester.widget<FilledButton>(button(s.save)).onPressed, isNull);
      final deny = find.widgetWithText(TextField, s.serverNetworkDeny);
      // A valid prefix must never become a saveable rule when a paste is cut short.
      final padded = '192.0.2.1\n${' ' * 1100}';
      await tester.enterText(deny, '${padded}invalid');
      await tester.pump();
      expect(
        tester.widget<TextField>(deny).controller!.text,
        '${padded}invalid',
      );
      expect(tester.widget<FilledButton>(button(s.save)).onPressed, isNull);
      await tester.enterText(deny, '${padded}192.0.2.2');
      await tester.pump();
      expect(tester.widget<FilledButton>(button(s.save)).onPressed, isNotNull);
      await tester.enterText(deny, '192.0.2.1/24');
      await tester.pump();
      expect(find.text(s.serverNetworkInvalid), findsOneWidget);
      await tap(find.text(s.cancel));
      expect(revision, 2);
      await tap(find.text(s.serverNetworkPolicy));
      final total = find.byKey(ValueKey(s.serverNetworkTotal));
      final perIp = find.byKey(ValueKey(s.serverNetworkPerIp));
      await tester.enterText(total, '1');
      await tester.pump();
      expect(tester.widget<TextField>(perIp).controller!.text, '1');
      await tester.enterText(total, '512');
      await tester.pump();
      expect(tester.widget<TextField>(perIp).controller!.text, '4');
      await tester.enterText(perIp, '513');
      await tester.pump();
      expect(
        find.text(s.serverNetworkLimitInvalid(maxServerUint32)),
        findsOneWidget,
      );
      expect(tester.widget<FilledButton>(button(s.save)).onPressed, isNull);
      await tester.enterText(perIp, '256');
      await tester.pump();
      await tap(button(s.save));
      expect(revision, 3);
      expect(rules['maxConnections'], 512);
      expect(rules['maxPerIp'], 256);
      await tap(find.text(s.serverNetworkPolicy));
      await tap(find.text(s.serverNetworkUnlimited));
      expect(total, findsNothing);
      await captureWidgetScreenshot(tester, root, 'network-policy');
      await tester.enterText(deny, '192.0.2.23/32');
      await tester.pump();
      await tap(button(s.save));
      expect(revision, 4);
      expect(rules['maxConnections'], isNull);
      expect(rules['maxPerIp'], 256);
      expect(rules['deny'], ['192.0.2.23']);
      expect(find.byType(AlertDialog), findsNothing);
      await tap(find.text(s.serverNetworkPolicy));
      stale = true;
      final allow = find.widgetWithText(TextField, s.serverNetworkAllow);
      await tester.enterText(allow, '192.0.2.0/25');
      await tester.enterText(deny, '');
      await tester.pump();
      await tap(button(s.save));
      expect(find.text(s.serverNetworkChanged), findsOneWidget);
      expect(
        find.text(s.serverNetworkCurrentValue('192.0.2.66')),
        findsOneWidget,
      );
      expect(
        find.text(s.serverNetworkDraftValue(s.serverNetworkEmpty)),
        findsOneWidget,
      );
      expect(tester.widget<FilledButton>(button(s.save)).onPressed, isNull);
      expect(writes, 3);
      expect(tester.widget<TextField>(deny).controller!.text, '192.0.2.66');
      expect(tester.widget<TextField>(allow).controller!.text, '192.0.2.0/25');
      expect(tester.widget<TextField>(perIp).controller!.text, '128');
      stale = false;
      await tap(find.text(s.serverNetworkUseEdits));
      expect(tester.widget<TextField>(deny).controller!.text, isEmpty);
      expect(writes, 3);
      await tap(button(s.save));
      expect(writes, 4);
      expect(rules['deny'], isEmpty);
      expect(rules['allow'], ['192.0.2.0/25']);
      expect(rules['maxPerIp'], 128);

      await tap(find.text(s.serverNetworkPolicy));
      uncertain = true;
      failRead = true;
      await tester.enterText(deny, '192.0.2.99');
      await tester.pump();
      await tap(button(s.save));
      expect(writes, 5);
      expect(find.text(s.serverNetworkReadFailed), findsOneWidget);
      expect(find.text(s.accountManagementUnknown), findsOneWidget);
      expect(tester.widget<FilledButton>(button(s.save)).onPressed, isNull);
      failRead = false;
      await tap(find.text(s.serverNetworkRetry));
      expect(writes, 5);
      expect(find.text(s.serverNetworkVerified), findsOneWidget);
      expect(tester.widget<FilledButton>(button(s.save)).onPressed, isNull);
      await tap(find.text(s.cancel));
      uncertain = false;

      final proposed = {
        ...rules,
        'allow': ['192.0.2.45'],
      };
      final update = ServerNetworkPolicy.parse({
        'scope': 'a' * 64,
        'revision': revision,
        'rules': proposed,
      });
      final submitted = account.management!.networkPolicy(update: update);
      (proposed['allow'] as List).clear();
      proposed['maxPerIp'] = 0;
      expect(await submitted, isNotNull);
      expect(rules['maxPerIp'], 128);
      expect(rules['allow'], ['192.0.2.45']);
      await tap(find.byKey(const ValueKey('open-serverUsers')));
      expect((directoryReads, policyReads, detailReads), (1, 0, 0));
      expect(find.text(s.avatarReviewQueue), findsNothing);
      await tap(find.text(s.profileModeration));
      expect(find.text(s.avatarReviewQueue), findsOneWidget);
      expect((directoryReads, policyReads, detailReads), (1, 1, 0));
      await tap(find.text(s.profileModeration));
      await tap(find.text(user));
      expect((directoryReads, policyReads, detailReads), (1, 1, 1));
      expect(find.text('lin@example.test'), findsOneWidget);
      expect(find.text('192.0.2.17\n198.51.100.28'), findsOneWidget);
      await captureWidgetScreenshot(tester, root, 'user-connections');
      tester.view.physicalSize = const Size(390, 720);
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      await captureWidgetScreenshot(tester, root, 'user-connections-narrow');
      await tap(find.text(s.close));
      await tap(find.text(deletedUser));
      final details = find.byType(AlertDialog);
      expect(
        find.descendant(of: details, matching: find.text(s.serverUserDeleted)),
        findsOneWidget,
      );
      expect(
        find.descendant(of: details, matching: find.text(s.serverUserEmail)),
        findsNothing,
      );
      expect(
        find.descendant(
          of: details,
          matching: find.text(s.serverUserConnections),
        ),
        findsNothing,
      );
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );
}
