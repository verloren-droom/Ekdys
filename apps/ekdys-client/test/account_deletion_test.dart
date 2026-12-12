import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/account_platform.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/widgets/account/account_panel.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/server_connection.dart';
import 'support/widget_screenshots.dart';

void main() {
  ScreenshotTestBinding();
  setUpAll(loadClientLanguages);

  testWidgets('deletion confirmation is pinned to the displayed session', (
    tester,
  ) async {
    const channel = MethodChannel('app.ekdys/account');
    const accountId = 'user:1234567890abcdef1234567890abcdef';
    const otherId = 'user:abcdef0123456789abcdef0123456789';
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    var signedInId = accountId;
    messenger.setMockMethodCallHandler(channel, (call) async {
      return switch (call.method) {
        'signIn' => {
          'id': signedInId,
          'traffic': {'uploaded': 0, 'downloaded': 0, 'elapsedMicros': 1},
        },
        'cancel' => null,
        _ => throw StateError('Unexpected account method ${call.method}'),
      };
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));

    final runtime = TestServerRuntime()..passwordOnly = true;
    final account = AccountConnection(
      capabilities: const {AccountCapability.signIn},
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    addTearDown(account.dispose);
    final strings = ClientStrings.resolve(const Locale('zh'));
    await account.saveServer(runtime.origin, Uint8List.fromList([123, 125]));
    expect(await account.signIn({}), isTrue);
    await loadScreenshotFonts(tester);
    final root = GlobalKey();
    await tester.binding.setSurfaceSize(const Size(720, 720));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    var deletions = 0;
    Future<void> delete() async => deletions++;

    Future<void> render({required bool deletionAvailable}) async {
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
            home: Scaffold(
              body: Column(
                children: [
                  PageHeader(
                    page: ClientPage.account,
                    strings: strings,
                    onOpen: (_) {},
                    padding: const EdgeInsets.all(12),
                  ),
                  Expanded(
                    child: AccountPanel(
                      connection: account,
                      owner: account.id!,
                      strings: strings,
                      onSignOut: () {},
                      onChangePassword: () {},
                      onSwitchAccount: () {},
                      onDeleteAccount: deletionAvailable ? delete : null,
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
    }

    final button = find.byKey(const ValueKey('account-details-delete'));
    final confirm = find.byKey(const ValueKey('account-delete-confirm'));
    final signOut = find.byKey(const ValueKey('account-details-sign-out'));
    await render(deletionAvailable: false);
    expect(button, findsNothing);
    await render(deletionAvailable: true);
    expect(button.hitTestable(), findsNothing);
    final signOutPosition = tester.getRect(signOut);
    await tester.ensureVisible(button);
    await tester.pumpAndSettle();
    expect(button.hitTestable(), findsOneWidget);
    expect(tester.getRect(signOut), signOutPosition);
    await captureWidgetScreenshot(tester, root, 'account-deletion-page');
    await tester.tap(button);
    await tester.pumpAndSettle();
    expect(find.text(strings.accountDeleteTarget(accountId)), findsOneWidget);
    expect(
      find.text(strings.accountDeleteServer(runtime.origin)),
      findsOneWidget,
    );
    await captureWidgetScreenshot(
      tester,
      root,
      'account-deletion-confirmation',
    );
    await tester.tap(find.widgetWithText(TextButton, strings.cancel));
    await tester.pumpAndSettle();
    expect(deletions, 0);

    await tester.tap(button);
    await tester.pumpAndSettle();
    await account.close();
    signedInId = otherId;
    expect(await account.signIn({}), isTrue);
    await render(deletionAvailable: true);
    await tester.tap(confirm);
    await tester.pumpAndSettle();
    expect(deletions, 0);

    await tester.tap(button);
    await tester.pumpAndSettle();
    expect(find.text(strings.accountDeleteTarget(otherId)), findsOneWidget);
    await tester.tap(confirm);
    await tester.pumpAndSettle();
    expect(deletions, 1);

    await tester.binding.setSurfaceSize(const Size(360, 640));
    await tester.pumpAndSettle();
    await tester.ensureVisible(button);
    await tester.pumpAndSettle();
    await tester.tap(button);
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
    expect(confirm.hitTestable(), findsOneWidget);
    await captureWidgetScreenshot(tester, root, 'account-deletion-compact');
    await tester.tap(find.widgetWithText(TextButton, strings.cancel));
    await tester.pumpAndSettle();
    expect(deletions, 1);
  });
}
