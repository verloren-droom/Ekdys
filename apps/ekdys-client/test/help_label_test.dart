import 'package:ekdys_client/widgets/help_label.dart';
import 'package:ekdys_client/widgets/settings/settings_row.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  testWidgets('help stays beside the label and never toggles its setting', (
    tester,
  ) async {
    var changes = 0;
    const label = 'Sync';
    const message = 'Sync continues in the tray.';
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SettingsSwitchRow(
            switchKey: const ValueKey('sync'),
            label: label,
            detail: const Text('A longer status below the label'),
            help: message,
            value: false,
            onChanged: (_) => changes++,
          ),
        ),
      ),
    );
    final button = find.byIcon(Icons.help_outline_rounded);
    final text = tester.getRect(find.text(label));
    expect(tester.getRect(button).left, greaterThan(text.right));
    expect(tester.getCenter(button).dy, closeTo(text.center.dy, 1));
    expect(find.text(message), findsNothing);
    await tester.tap(button);
    await tester.pumpAndSettle();
    expect(find.text(message), findsOneWidget);
    await tester.tap(find.byIcon(Icons.help_rounded));
    await tester.pumpAndSettle();
    expect(find.text(message), findsNothing);
    await tester.tap(button);
    await tester.pumpAndSettle();
    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    expect(find.text(message), findsNothing);
    expect(changes, 0);
    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    expect(changes, 1);
  });

  testWidgets('keyboard help fits enlarged text and closes with its owner', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(320, 480);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    const message = 'Leave the value blank to set it automatically.';
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: MediaQuery(
            data: const MediaQueryData(textScaler: TextScaler.linear(2)),
            child: const HelpLabel(
              message: message,
              child: Text('Sync and review intervals'),
            ),
          ),
        ),
      ),
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.tab);
    await tester.pumpAndSettle();
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await tester.pumpAndSettle();
    expect(find.text(message), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(find.text(message), findsNothing);
    await tester.tap(find.byTooltip(message));
    await tester.pumpAndSettle();
    expect(find.text(message), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpAndSettle();
    expect(find.text(message), findsNothing);
    expect(tester.takeException(), isNull);
  });
}
