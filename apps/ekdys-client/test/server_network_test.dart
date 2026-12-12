import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/account_platform.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:ekdys_client/widgets/server/server_management_panel.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/server_connection.dart';
import 'support/widget_screenshots.dart';

void main() {
  ScreenshotTestBinding();
  setUpAll(loadClientLanguages);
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
        capabilities: const {AccountCapability.signIn},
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
        'history': [],
        'resources': null,
        'userDirectory': true,
      };
      var revision = 2;
      var rules = <String, Object?>{
        'allow': ['192.0.2.0/24'],
        'deny': ['192.0.2.42'],
        'maxConnections': 8,
        'maxPerIp': 4,
      };
      var stale = false;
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
            expect(policy['scope'], 'a' * 64);
            expect(policy['revision'], revision);
            if (stale) {
              return {'state': 'rejected', 'code': 'network_policy_changed'};
            }
            rules = Map.from(policy['rules']);
            revision++;
          }
          return {'scope': 'a' * 64, 'revision': revision, 'rules': rules};
        }
        if (action case {'profile-moderation': _}) {
          return {
            'revision': 0,
            'avatar_review': false,
            'nickname_filter': true,
            'words': <String>[],
          };
        }
        if (action case {'users': _}) {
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
                  ? const ClientThemeConfig()
                  : const ClientThemeConfig(fontFamily: 'Preview'),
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

      expect(tester.widget<FilledButton>(button(s.save)).onPressed, isNull);
      final deny = find.widgetWithText(TextField, s.serverNetworkDeny);
      await tester.enterText(deny, '192.0.2.1/24');
      await tester.pump();
      expect(find.text(s.serverNetworkInvalid), findsOneWidget);
      await tap(find.text(s.cancel));
      expect(revision, 2);
      await tap(find.text(s.serverNetworkPolicy));
      await tap(find.byKey(ValueKey(s.serverNetworkTotal)));
      await tap(find.text(s.serverNetworkUnlimited).last);
      await captureWidgetScreenshot(tester, root, 'network-policy');
      await tester.enterText(deny, '192.0.2.23/32');
      await tester.pump();
      await tap(button(s.save));
      expect(revision, 3);
      expect(rules['maxConnections'], isNull);
      expect(rules['maxPerIp'], 4);
      expect(rules['deny'], ['192.0.2.23']);
      expect(find.byType(AlertDialog), findsNothing);
      await tap(find.text(s.serverNetworkPolicy));
      stale = true;
      await tester.enterText(deny, '');
      await tester.pump();
      await tap(button(s.save));
      expect(find.text(s.serverNetworkChanged), findsOneWidget);
      expect(tester.widget<FilledButton>(button(s.save)).onPressed, isNull);
      await tap(find.text(s.cancel));
      await tap(find.byKey(const ValueKey('open-serverUsers')));
      await tap(find.text(s.loadServerUsers));
      await tap(find.text(user));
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
