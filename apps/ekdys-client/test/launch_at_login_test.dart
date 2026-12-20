import 'dart:async';

import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/settings/launch_at_login_row.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const channel = MethodChannel('app.ekdys/client');
  final control = find.byKey(const ValueKey('settings-launch-at-login'));
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  tearDown(() => messenger.setMockMethodCallHandler(channel, null));

  Future<void> openSettings(WidgetTester tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: LaunchAtLoginRow(
            strings: ClientStrings.resolve(const Locale('en')),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
  }

  Future<void> checkStatusHelp(
    WidgetTester tester,
    String message, {
    bool needsAttention = true,
  }) async {
    expect(find.text(message), findsNothing);
    final icon = needsAttention
        ? Icons.error_outline_rounded
        : Icons.help_outline_rounded;
    expect(find.byIcon(icon), findsOneWidget);
    await tester.tap(find.byIcon(icon));
    await tester.pumpAndSettle();
    expect(find.text(message), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(find.text(message), findsNothing);
  }

  testWidgets('toggle waits for system confirmation and can be turned off', (
    tester,
  ) async {
    final enabling = Completer<String>();
    var status = 'disabled';
    messenger.setMockMethodCallHandler(channel, (call) async {
      switch (call.method) {
        case 'getLaunchAtLogin':
          expect(call.arguments, isNull);
          return status;
        case 'setLaunchAtLogin':
          return status = call.arguments == true
              ? await enabling.future
              : 'disabled';
        default:
          fail('Unexpected method: ${call.method}');
      }
    });

    await openSettings(tester);
    final strings = ClientStrings.resolve(const Locale('en'));
    expect(find.text(strings.launchAtLoginDescription), findsNothing);
    await tester.tap(find.byIcon(Icons.help_outline_rounded));
    await tester.pumpAndSettle();
    expect(find.text(strings.launchAtLoginDescription), findsOneWidget);
    expect(find.byType(AlertDialog), findsNothing);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(find.text(strings.launchAtLoginDescription), findsNothing);
    expect(tester.widget<Switch>(control).value, isFalse);
    final title = find.text(strings.launchAtLogin);
    final titleCenter = tester.getCenter(title);
    final switchCenter = tester.getCenter(control);
    await tester.tapAt(
      Offset((titleCenter.dx + switchCenter.dx) / 2, titleCenter.dy),
    );
    await tester.pumpAndSettle();
    expect(tester.widget<Switch>(control).onChanged, isNotNull);
    await tester.tap(title);
    await tester.pumpAndSettle();
    expect(tester.widget<Switch>(control).value, isFalse);
    expect(tester.widget<Switch>(control).onChanged, isNotNull);
    await tester.tap(control);
    await tester.pump();
    expect(tester.widget<Switch>(control).value, isFalse);
    expect(tester.widget<Switch>(control).onChanged, isNull);
    enabling.complete('enabled');
    await tester.pumpAndSettle();
    expect(tester.widget<Switch>(control).value, isTrue);

    await tester.pumpWidget(const SizedBox.shrink());
    await openSettings(tester);
    expect(tester.widget<Switch>(control).value, isTrue);
    await tester.tap(control);
    await tester.pumpAndSettle();
    expect(tester.widget<Switch>(control).value, isFalse);
    expect(status, 'disabled');
  });

  testWidgets('failed changes read back state and focus refreshes approval', (
    tester,
  ) async {
    final strings = ClientStrings.resolve(const Locale('en'));
    var status = 'disabled';
    var reads = 0;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'getLaunchAtLogin') {
        reads++;
        return status;
      }
      if (call.method == 'setLaunchAtLogin') {
        expect(call.arguments, isTrue);
        throw PlatformException(code: 'launch_at_login_failed');
      }
      fail('Unexpected method: ${call.method}');
    });

    await openSettings(tester);
    await tester.tap(control);
    await tester.pumpAndSettle();
    expect(reads, 2);
    expect(tester.widget<Switch>(control).value, isFalse);
    await checkStatusHelp(tester, strings.launchAtLoginSaveFailed);

    status = 'approvalRequired';
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(reads, 3);
    expect(tester.widget<Switch>(control).value, isTrue);
    await checkStatusHelp(tester, strings.launchAtLoginApproval);

    status = 'enabled';
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(find.text(strings.launchAtLoginApproval), findsNothing);
    expect(find.byIcon(Icons.error_outline_rounded), findsNothing);
  });

  testWidgets(
    'resumes during a pending login change trigger one final status read',
    (tester) async {
      final write = Completer<String>();
      var reads = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'getLaunchAtLogin') {
          reads++;
          return 'disabled';
        }
        return write.future;
      });
      await openSettings(tester);
      await tester.tap(control);
      await tester.pump();
      for (var i = 0; i < 2; i++) {
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.inactive,
        );
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        );
      }
      expect(reads, 1);
      write.complete('approvalRequired');
      await tester.pumpAndSettle();
      expect(reads, 2);
      expect(tester.widget<Switch>(control).value, isFalse);
      expect(tester.widget<Switch>(control).onChanged, isNotNull);
    },
  );

  testWidgets('unsupported platforms hide the control and conflicts block it', (
    tester,
  ) async {
    var status = 'unsupported';
    messenger.setMockMethodCallHandler(channel, (call) async {
      expect(call.method, 'getLaunchAtLogin');
      return status;
    });
    await openSettings(tester);
    expect(control, findsNothing);

    await tester.pumpWidget(const SizedBox.shrink());
    status = 'conflict';
    await openSettings(tester);
    expect(tester.widget<Switch>(control).onChanged, isNull);
    await checkStatusHelp(
      tester,
      ClientStrings.resolve(const Locale('en')).launchAtLoginConflict,
    );
  });

  testWidgets('macOS can register a missing item from a stable app location', (
    tester,
  ) async {
    final strings = ClientStrings.resolve(const Locale('en'));
    var status = 'temporaryLocation';
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'getLaunchAtLogin') return status;
      expect(call.method, 'setLaunchAtLogin');
      expect(call.arguments, isTrue);
      return status = 'approvalRequired';
    });

    await openSettings(tester);
    expect(tester.widget<Switch>(control).onChanged, isNull);
    await checkStatusHelp(tester, strings.launchAtLoginTemporaryLocation);

    await tester.pumpWidget(const SizedBox.shrink());
    status = 'notFound';
    await openSettings(tester);
    await checkStatusHelp(
      tester,
      strings.launchAtLoginNotFound,
      needsAttention: false,
    );
    await tester.tap(control);
    await tester.pumpAndSettle();
    await checkStatusHelp(tester, strings.launchAtLoginApproval);
    expect(tester.widget<Switch>(control).value, isTrue);
  });
}
