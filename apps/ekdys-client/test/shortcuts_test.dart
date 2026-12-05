import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/shortcuts.dart';
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:ekdys_client/widgets/plugins/plugin_manager_panel.dart';
import 'package:ekdys_client/widgets/settings/settings_panel.dart';
import 'package:ekdys_client/widgets/settings/theme_panel.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/keyboard.dart';

Future<void> press(WidgetTester tester, LogicalKeyboardKey key) async {
  final modifier =
      defaultTargetPlatform == TargetPlatform.macOS ||
          defaultTargetPlatform == TargetPlatform.iOS
      ? LogicalKeyboardKey.metaLeft
      : LogicalKeyboardKey.controlLeft;
  await tester.sendKeyDownEvent(modifier);
  await tester.sendKeyEvent(key);
  await tester.sendKeyUpEvent(modifier);
  await tester.pumpAndSettle();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(loadClientLanguages);

  test(
    'missing shortcuts use defaults, empty values disable and survive restore',
    () {
      final keymap = ClientKeymap.read({
        'plugins': '',
        'workspace': null,
        'settings': ' primary + k ',
      });
      expect(keymap.bindings[ClientCommand.plugins], isNull);
      expect(keymap.bindings[ClientCommand.workspace], isNull);
      expect(keymap.bindings[ClientCommand.settings]!.source, 'Primary+K');
      expect(
        keymap.bindings[ClientCommand.toggleNavigation]!.source,
        'Primary+B',
      );
      expect(ClientKeymap.read(keymap.toJson()).toJson(), keymap.toJson());
      for (final source in [null, '', <String, dynamic>{}]) {
        expect(
          ClientKeymap.read(source).toJson(),
          const ClientKeymap().toJson(),
        );
      }
      expect(
        ClientKeymap.read({'settings': ' \t '})
            .bindings[ClientCommand.settings],
        isNull,
      );
      final functionKey = KeyChord.parse('F12');
      expect(functionKey.key, LogicalKeyboardKey.f12);
      expect(functionKey.activator(TargetPlatform.windows).control, isFalse);
    },
  );

  test(
    'conflicts include defaults, modifier order and both Primary mappings',
    () {
      for (final overrides in [
        {'plugins': 'Primary+Comma'},
        {'plugins': 'Ctrl+Comma'},
        {'plugins': 'Meta+Comma'},
        {'plugins': 'Shift+Primary+A'},
        {'plugins': 'F1', 'settings': 'f1'},
        {'plugins': 'Ctrl+Alt+K', 'settings': 'Alt+Ctrl+K'},
      ]) {
        expect(
          () => ClientKeymap.read(overrides),
          throwsA(
            isA<FormatException>().having(
              (error) => error.message,
              'message',
              'shortcut_conflict',
            ),
          ),
          reason: '$overrides',
        );
      }
      final keymap = ClientKeymap.read({
        'plugins': 'Primary+Comma',
        'settings': '',
        'workspace': 'Primary+Shift+Comma',
      });
      expect(keymap.bindings[ClientCommand.settings], isNull);
      expect(
        keymap.bindings[ClientCommand.plugins]!
            .activator(TargetPlatform.macOS)
            .meta,
        isTrue,
      );
      expect(
        keymap.bindings[ClientCommand.plugins]!
            .activator(TargetPlatform.windows)
            .control,
        isTrue,
      );
    },
  );

  test(
    'shortcut input rejects unknown actions, typing keys and malformed chords',
    () {
      for (final overrides in <Object>[
        {'consent': 'Primary+Y'},
        {'run': 'shell'},
        {
          'settings': ['Primary+K'],
        },
        {'settings': 1},
        {'settings': 'K'},
        {'settings': 'Alt+K'},
        {'settings': 'Primary+Enter'},
        {'settings': 'Primary+Escape'},
        {'settings': 'Primary+Tab'},
        {'settings': 'Primary+Primary+K'},
        {'settings': 'Ctrl++K'},
        {'settings': 'Cmd+K'},
        {'settings': 'Primary+F13'},
        {'settings': 'Primary+\u202eK'},
        {'settings': 'Primary+${'K' * 65}'},
        [],
      ]) {
        expect(
          () => ClientKeymap.read(overrides),
          throwsFormatException,
          reason: '$overrides',
        );
      }
    },
  );

  testWidgets(
    'exact modifiers, repeats, text editing and dialogs keep their scope',
    (tester) async {
      mockKeyboardPresence(true);
      var called = 0;
      final controller = TextEditingController(text: 'editable');
      addTearDown(controller.dispose);
      final focus = FocusNode();
      addTearDown(focus.dispose);
      final editorVisible = ValueNotifier(true);
      addTearDown(editorVisible.dispose);
      final keymap = ClientKeymap.read({'settings': 'Primary+A'});
      await tester.pumpWidget(
        MaterialApp(
          home: Builder(
            builder: (context) => ClientShortcuts(
              keymap: keymap,
              commands: {ClientCommand.settings: () => called++},
              child: Scaffold(
                body: Column(
                  children: [
                    ValueListenableBuilder(
                      valueListenable: editorVisible,
                      builder: (context, visible, child) =>
                          visible ? child! : const SizedBox.shrink(),
                      child: TextField(
                        controller: controller,
                        focusNode: focus,
                      ),
                    ),
                    TextButton(
                      onPressed: () => showDialog<void>(
                        context: context,
                        builder: (_) =>
                            const AlertDialog(content: Text('Dialog')),
                      ),
                      child: const Text('Open'),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final modifier = defaultTargetPlatform == TargetPlatform.macOS
          ? LogicalKeyboardKey.metaLeft
          : LogicalKeyboardKey.controlLeft;
      await tester.sendKeyDownEvent(modifier);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.keyA);
      await tester.sendKeyRepeatEvent(LogicalKeyboardKey.keyA);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyA);
      await tester.sendKeyUpEvent(modifier);
      expect(called, 1);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await press(tester, LogicalKeyboardKey.keyA);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      expect(called, 1);
      focus.requestFocus();
      await tester.pumpAndSettle();
      await press(tester, LogicalKeyboardKey.keyA);
      expect(called, 1);
      expect(
        controller.selection,
        const TextSelection(baseOffset: 0, extentOffset: 8),
      );
      editorVisible.value = false;
      await tester.pumpAndSettle();
      await press(tester, LogicalKeyboardKey.keyA);
      expect(called, 2);
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      await press(tester, LogicalKeyboardKey.keyA);
      expect(called, 2);
      expect(find.byType(AlertDialog), findsOneWidget);
    },
  );

  testWidgets(
    'shortcut edits apply immediately, reject duplicates and survive theme changes',
    (tester) async {
      mockKeyboardPresence(true);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final themes = ThemeLibrary();
      addTearDown(themes.dispose);
      final preferences = PresentationPreferences();
      addTearDown(preferences.dispose);
      await tester.pumpWidget(
        EkdysClient(
          bridge: ClientBridge(),
          themes: themes,
          preferences: preferences,
        ),
      );
      await tester.pumpAndSettle();
      await press(tester, LogicalKeyboardKey.comma);
      expect(find.byType(SettingsPanel), findsOneWidget);
      await tester.scrollUntilVisible(
        find.byKey(const ValueKey('keyboard-shortcuts')),
        160,
        scrollable: find
            .descendant(
              of: find.byKey(const ValueKey('settings-scroll')),
              matching: find.byType(Scrollable),
            )
            .first,
      );
      await tester.tap(find.byKey(const ValueKey('keyboard-shortcuts')));
      await tester.pumpAndSettle();
      final record = find.byKey(const ValueKey('record-shortcut-settings'));
      final save = find.byKey(const ValueKey('keyboard-shortcuts-save'));
      await tester.tap(record);
      await tester.pumpAndSettle();
      await press(tester, LogicalKeyboardKey.digit1);
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(
        find.text(ClientStrings.resolve(const Locale('en')).shortcutConflict),
        findsOneWidget,
      );
      expect(
        preferences.keymap.bindings[ClientCommand.settings]!.source,
        'Primary+Comma',
      );
      await tester.tap(
        find.descendant(
          of: find.byType(AlertDialog).last,
          matching: find.widgetWithText(TextButton, 'Close'),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('clear-shortcut-plugins')));
      await tester.tap(record);
      await tester.pumpAndSettle();
      await press(tester, LogicalKeyboardKey.keyK);
      await tester.tap(save);
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('keyboard-shortcuts-dialog')),
        findsNothing,
      );
      await themes.importPackages([ThemePackage.json('{"name":"Inkwell"}')]);
      await themes.apply(1);
      await tester.pumpAndSettle();
      await press(tester, LogicalKeyboardKey.digit1);
      expect(find.byType(SettingsPanel), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('navigation-plugins')));
      await tester.pumpAndSettle();
      await press(tester, LogicalKeyboardKey.comma);
      expect(find.byType(PluginManagerPanel), findsOneWidget);
      await press(tester, LogicalKeyboardKey.keyK);
      expect(find.byType(SettingsPanel), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    },
  );

  testWidgets(
    'theme import rejects shortcut configuration and preserves the library',
    (tester) async {
      mockKeyboardPresence(true);
      final themes = ThemeLibrary();
      addTearDown(themes.dispose);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ThemePanel(
              strings: ClientStrings.resolve(const Locale('en')),
              library: themes,
              selectFiles: () async => [
                ThemePackage.json(
                  '{"name":"Conflict","shortcuts":{"plugins":"Primary+Comma"}}',
                ),
              ],
            ),
          ),
        ),
      );
      await tester.tap(find.byKey(const ValueKey('theme-import')));
      await tester.pumpAndSettle();
      expect(
        find.text(ClientStrings.resolve(const Locale('en')).themeInvalid),
        findsOneWidget,
      );
      // Import uses the same validation for disk JSON, ZIP and persisted config.
      await expectLater(
        () => themes.importPackages([
          ThemePackage.json('{"name":"Valid"}'),
          ThemePackage.json(
            '{"name":"Conflict","shortcuts":{"plugins":"Primary+Comma"}}',
          ),
        ]),
        throwsFormatException,
      );
      expect(themes.themes.length, 1);
      expect(themes.activeId, 0);
    },
  );
}
