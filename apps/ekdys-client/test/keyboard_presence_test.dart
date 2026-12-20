import 'package:ekdys_client/platform/keyboard_presence.dart';
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/settings/keyboard_shortcuts_panel.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('overlapping windows share one live keyboard subscription', (
    tester,
  ) async {
    const channel = EventChannel('app.ekdys/keyboard');
    final messenger = tester.binding.defaultBinaryMessenger;
    late MockStreamHandlerEventSink events;
    var listens = 0;
    var cancels = 0;
    messenger.setMockStreamHandler(
      channel,
      MockStreamHandler.inline(
        onListen: (_, sink) {
          listens++;
          events = sink;
          sink.success(true);
        },
        onCancel: (_) => cancels++,
      ),
    );
    addTearDown(() => messenger.setMockStreamHandler(channel, null));
    final first = KeyboardPresence();
    await tester.pump();
    expect(first.value, isTrue);
    final second = KeyboardPresence();
    expect(second.value, isTrue);
    first.dispose();
    await tester.pump();
    expect(listens, 1);
    expect(cancels, 0);
    events.success(false);
    await tester.pump();
    expect(second.value, isFalse);
    events.success(true);
    await tester.pump();
    second.dispose();
    await tester.pump();
    expect(cancels, 1);
    final fresh = KeyboardPresence();
    expect(fresh.value, isFalse);
    await tester.pump();
    expect(fresh.value, isTrue);
    fresh.dispose();
    await tester.pump();
    expect(listens, 2);
    expect(cancels, 2);
  });

  for (final platform in [
    TargetPlatform.android,
    TargetPlatform.iOS,
    TargetPlatform.macOS,
    TargetPlatform.windows,
    TargetPlatform.linux,
  ]) {
    testWidgets(
      '$platform hides keyboard help until connected and removes it on detach',
      (tester) async {
        debugDefaultTargetPlatformOverride = platform;
        addTearDown(() => debugDefaultTargetPlatformOverride = null);
        late MockStreamHandlerEventSink events;
        var cancelled = false;
        tester.binding.defaultBinaryMessenger.setMockStreamHandler(
          const EventChannel('app.ekdys/keyboard'),
          MockStreamHandler.inline(
            onListen: (_, sink) {
              events = sink;
              sink.success(false);
            },
            onCancel: (_) => cancelled = true,
          ),
        );
        final keyboard = KeyboardPresence();
        final preferences = PresentationPreferences();
        addTearDown(preferences.dispose);
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: KeyboardShortcutsPanel(
                strings: ClientStrings.resolve(const Locale('en')),
                preferences: preferences,
                keyboard: keyboard,
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        final section = find.byKey(const ValueKey('keyboard-shortcuts'));
        expect(section, findsNothing);
        events.success(true);
        await tester.pumpAndSettle();
        expect(section, findsOneWidget);
        await tester.tap(section);
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('shortcut-settings')), findsOneWidget);
        events.success(false);
        await tester.pumpAndSettle();
        expect(section, findsNothing);
        expect(
          find.byKey(const ValueKey('keyboard-shortcuts-dialog')),
          findsNothing,
        );
        events.success(true);
        await tester.pumpAndSettle();
        events.error(code: 'device_unavailable');
        await tester.pumpAndSettle();
        expect(section, findsNothing);
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pumpAndSettle();
        expect(cancelled, isFalse);
        keyboard.dispose();
        await tester.pump();
        expect(cancelled, isTrue);
        expect(tester.takeException(), isNull);
      },
    );
  }
}
