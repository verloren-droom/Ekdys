import 'dart:convert';

import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/display_text.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:ekdys_client/widgets/navigation/client_navigation.dart';
import 'package:ekdys_client/widgets/navigation/navigation_entry.dart';
import 'package:ekdys_client/widgets/file_drop_target.dart';
import 'package:ekdys_client/widgets/settings/theme_panel.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  test('compact sidebar accepts a 56 pixel icon rail and wider themes', () {
    expect(const NavigationAppearance().compactSidebarWidth, 56);
    for (final width in [56, 80, 104]) {
      final style = NavigationAppearance.read({'compactSidebarWidth': width});
      expect(style.compactSidebarWidth, width);
    }
    for (final width in [55, 105]) {
      expect(
        () => NavigationAppearance.read({'compactSidebarWidth': width}),
        throwsFormatException,
      );
    }
  });
  testWidgets(
    'Windows text roles share the Chinese fallback and preserve custom fonts',
    (_) async {
      final theme = clientTheme(
        Brightness.light,
        ThemeDocument.read({'name': 'Preview', 'fontFamily': 'Custom UI'}),
      ).textTheme;
      for (final style in [
        theme.titleMedium!,
        theme.titleSmall!,
        theme.bodyMedium!,
      ]) {
        expect(style.fontFamily, 'Custom UI');
        expect(style.fontFamilyFallback, [
          'Microsoft YaHei UI',
          'Microsoft YaHei',
        ]);
      }
    },
    variant: const TargetPlatformVariant({TargetPlatform.windows}),
  );
  testWidgets(
    'navigation uses the supplied package logo or the localized initial',
    (tester) async {
      final png = base64Decode(
        'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGPwyOn6DwAEfAI+naljPAAAAABJRU5ErkJggg==',
      );
      Future<void> show(Uint8List? bytes) => tester.pumpWidget(
        MaterialApp(
          home: NavigationGraphic(
            id: 'example.notes',
            label: 'Notes',
            size: 24,
            logo: bytes == null ? null : ValueNotifier<Uint8List?>(bytes),
          ),
        ),
      );
      await show(png);
      expect(find.image(MemoryImage(png)), findsOneWidget);
      await show(null);
      expect(find.text('N'), findsOneWidget);
      expect(find.byType(Image), findsNothing);
    },
  );
  test('theme input accepts appearance values and rejects behavior and unsafe sizes', () {
    final document = ThemeDocument.read(
      decodeThemeObject('''{
      "name":"Forest", "seedColor":"#087f5b", "fontScale":1.1,
      "light":{"highlight":"#086a43"}, "dark":{"highlight":"#6ee7b7"},
      "navigation":{"itemWidth":72,"sidebarWidth":224,"animationMs":0,"edgeHighlight":"#086A43","edgeHighlightWidth":3},
      "builtInIcons":{"plugins":null,"settings":"palette"}
    }'''),
    );
    final config = document.resolve(Brightness.light);
    expect(config.icon('plugins'), Icons.widgets_outlined);
    expect(config.icon('settings'), Icons.palette_outlined);
    expect(config.navigation.edgeHighlight, const Color(0xff086a43));
    expect(config.navigation.edgeHighlightWidth, 3);
    expect(ThemeDocument.read(document.toJson()).toJson(), document.toJson());
    final defaults = ThemeDocument.read({
      'name': 'Minimal',
      'seedColor': '',
      'fontScale': null,
      'navigation': {},
      'builtInIcons': {'plugins': null},
      'images': {'background': ''},
    }).resolve(Brightness.light);
    expect(defaults.seedColor, const ThemeAppearance().seedColor);
    expect(defaults.fontScale, 1);
    expect(defaults.icon('plugins'), Icons.widgets_outlined);
    expect(defaults.icon('settings'), Icons.settings_outlined);
    expect(defaults.images, isEmpty);
    expect(ThemeDocument.read({'name': '  我的主题  '}).name, '我的主题');
    expect(ThemeDocument.read({'name': '🌿' * 60}).name, '🌿' * 60);
    for (final source in [
      '{"onPressed":"delete"}',
      '{"permissions":[]}',
      '{"navigation":{"hideAccount":true}}',
      '{"builtInIcons":{"settings":"https://example.com/icon.svg"}}',
      '{"light":{"background":"transparent"}}',
      '{"dark":{"text":"#00000000"}}',
      '{"navigation":{"itemWidth":12}}',
      '{"navigation":{"animationMs":10000}}',
      '{"navigation":{"edgeHighlightWidth":0}}',
      '{"navigation":{"edgeHighlightWidth":5}}',
      '{"navigation":{"edgeHighlight":"transparent"}}',
      '{"fontScale":0}',
      '{"fontFamily":"bad\\u0000font"}',
      '{"name":""}',
      '{}',
      '{"name":null}',
      '{"name":"   "}',
      '{"name":"\\u200d"}',
      '{"name":"\\ufe0f"}',
      '{"name":"\\udb40\\udc61"}',
      '{"name":"\\ud82f\\udca0"}',
      '{"seedColor":123}',
      '{"name":"${'x' * maxThemeBytes}"}',
      '{"light":${'[' * 10}0${']' * 10}}',
    ]) {
      expect(
        () => ThemeDocument.read(decodeThemeObject(source)),
        throwsFormatException,
        reason: source.substring(0, source.length.clamp(0, 100)),
      );
    }
  });

  test('theme library protects default and applied themes and preserves state on save failure', () async {
    var saved = '';
    var failSave = false;
    final library = ThemeLibrary(
      persist: (source) async {
        if (failSave) throw StateError('storage_unavailable');
        saved = source;
      },
    );
    addTearDown(library.dispose);
    await library.importPackages([
      ThemePackage.json('{"name":"Forest","seedColor":"#087f5b"}'),
      ThemePackage.json('{"name":"Rose","seedColor":"#be185d"}'),
    ]);
    await library.apply(1);
    expect(library.canRemove(0), isFalse);
    expect(library.canRemove(1), isFalse);
    await expectLater(library.remove(0), throwsStateError);
    await expectLater(library.remove(1), throwsStateError);
    final restored = await loadTestThemes(saved);
    addTearDown(restored.dispose);
    expect(restored.active.name, 'Forest');
    expect(restored.themes.length, 3);
    await library.importPackages([
      ThemePackage.json('{"name":"Forest","seedColor":"#087f5b"}'),
    ]);
    expect(library.themes.length, 3);
    failSave = true;
    await expectLater(library.apply(2), throwsStateError);
    await expectLater(library.remove(2), throwsStateError);
    expect(library.activeId, 1);
    expect(library.themes.length, 3);
    expect(library.busy, isFalse);
    failSave = false;
    await expectLater(
      () => library.importPackages([
        ThemePackage.json('{"name":"New"}'),
        ThemePackage.json('{"script":"x"}'),
      ]),
      throwsFormatException,
    );
    expect(library.themes.length, 3);
    await library.apply(0);
    await library.remove(1);
    expect(library.themes.map((theme) => theme.id), [0, 2]);
    final reopened = await loadTestThemes(saved);
    addTearDown(reopened.dispose);
    expect(reopened.activeId, 0);
  });

  testWidgets(
    'settings import multiple themes, apply one and remove only inactive custom themes',
    (tester) async {
      tester.view.physicalSize = const Size(320, 650);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final library = ThemeLibrary();
      addTearDown(library.dispose);
      await tester.pumpWidget(
        MaterialApp(
          theme: clientTheme(Brightness.dark)
              .copyWith(visualDensity: VisualDensity.compact),
          home: Scaffold(
            body: SingleChildScrollView(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: ThemePanel(
                strings: ClientStrings.resolve(const Locale('en')),
                library: library,
                selectFiles: () async => [
                  ThemePackage.json('{"name":"Forest"}'),
                  ThemePackage.json('{"name":"Rose"}'),
                ],
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.byKey(const ValueKey('theme-import')));
      await tester.pumpAndSettle();
      expect(library.themes.length, 3);
      final imported = find.widgetWithText(SnackBar, 'Themes imported');
      expect(imported, findsOneWidget);
      await tester.pumpAndSettle(const Duration(seconds: 4));
      final drop = find.byType(FileDropTarget);
      final invalid = utf8.encode('{"name":"Ocean"}');
      final rejected = tester
          .widget<FileDropTarget>(drop)
          .onDropped(DroppedFile.bytes(invalid, name: 'other.txt'));
      await tester.pumpAndSettle();
      expect(library.themes.length, 3);
      await tester.tap(find.widgetWithText(TextButton, 'Close'));
      await tester.pumpAndSettle();
      await rejected;
      expect(invalid, everyElement(0));
      final bytes = utf8.encode('{"name":"Ocean"}');
      await tester
          .widget<FileDropTarget>(drop)
          .onDropped(DroppedFile.bytes(bytes, name: 'theme.json'));
      expect(bytes, everyElement(0));
      await tester.pumpAndSettle();
      expect(library.themes.last.config.name, 'Ocean');
      expect(imported, findsOneWidget);
      expect(library.activeId, 0);
      await library.remove(library.themes.last.id);
      await tester.pumpAndSettle();
      final selector = find.byKey(const ValueKey('theme-select'));
      final forest = find.byKey(const ValueKey('theme-option-1'));
      final menus = find.byType(MenuItemButton);
      final menuSurface = find
          .ancestor(of: forest, matching: find.byType(Material))
          .first;
      expect(tester.widget(selector), isA<OutlinedButton>());
      await tester.tap(selector);
      await tester.pumpAndSettle();
      expect(menus, findsNWidgets(3));
      final buttonBounds = tester.getRect(selector);
      final menuBounds = tester.getRect(menuSurface);
      expect(menuBounds.left, closeTo(buttonBounds.left, 1));
      expect(menuBounds.right, closeTo(buttonBounds.right, 1));
      expect(
        menuBounds.bottom - tester.getRect(menus.last).bottom,
        inInclusiveRange(0, 24),
      );
      expect(find.byKey(const ValueKey('theme-remove-0')), findsNothing);
      expect(find.byKey(const ValueKey('theme-remove-1')), findsOneWidget);
      await tester.tap(forest);
      await tester.pumpAndSettle();
      expect(library.activeId, 1);
      expect(menus, findsNothing);
      expect(
        find.descendant(of: selector, matching: find.text('Forest')),
        findsOneWidget,
      );
      expect(
        find.descendant(of: selector, matching: find.textContaining('Applied')),
        findsNothing,
      );
      await tester.tap(selector);
      await tester.pumpAndSettle();
      expect(
        find.descendant(of: forest, matching: find.byIcon(Icons.check_rounded)),
        findsOneWidget,
      );
      expect(find.byKey(const ValueKey('theme-remove-1')), findsNothing);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(menus, findsNothing);
      await tester.tap(find.byKey(const ValueKey('theme-select')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('theme-remove-2')));
      await tester.pumpAndSettle();
      expect(find.text('Remove the theme “Rose”?'), findsOneWidget);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(library.themes.length, 3);
      await tester.tap(selector);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('theme-remove-2')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('confirm-theme-remove')));
      await tester.pumpAndSettle();
      expect(library.themes.map((theme) => theme.id), [0, 1]);

      await library.importPackages([
        for (var index = 1; index < library.limits.count; index++)
          ThemePackage.json('{"name":"Theme $index"}'),
      ]);
      await tester.pumpAndSettle();
      await tester.tap(selector);
      await tester.pumpAndSettle();
      final lastTheme = find.text('Theme ${library.limits.count - 1}');
      expect(tester.getSize(menuSurface).height, closeTo(300, 1));
      expect(lastTheme, findsOneWidget);
      expect(lastTheme.hitTestable(), findsNothing);
      final list = find
          .ancestor(of: lastTheme, matching: find.byType(SingleChildScrollView))
          .first;
      final scroll = tester.widget<SingleChildScrollView>(list).controller!;
      scroll.jumpTo(scroll.position.maxScrollExtent);
      await tester.pumpAndSettle();
      expect(lastTheme.hitTestable(), findsOneWidget);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'text fallback and supplied icons share selected color across navigation layouts',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(390, 600);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final config = ThemeDocument.read(
        jsonDecode('''{"name":"Navigation","light":{"highlight":"#087f5b"},
      "navigation":{"itemWidth":72,"iconSize":24}}''') as Map<String, dynamic>,
      );
      final selected = ValueNotifier(0);
      addTearDown(selected.dispose);
      for (final horizontal in [true, false]) {
        for (final brightness in Brightness.values) {
          await tester.pumpWidget(
            ValueListenableBuilder<int>(
              valueListenable: selected,
              builder: (context, current, _) {
                final navigation = ClientNavigation(
                  horizontal: horizontal,
                  compact: false,
                  strings: ClientStrings.resolve(const Locale('en')),
                  onAccountAction: () {},
                  builtInEntries: const [],
                  pluginEntries: [
                    NavigationItem(
                      id: 'text',
                      label: '  笔记 Notebook',
                      selected: current == 0,
                      onPressed: () => selected.value = 0,
                    ),
                    NavigationItem(
                      id: 'icon',
                      label: 'Tools',
                      icon: Icons.extension_outlined,
                      selected: current == 1,
                      onPressed: () => selected.value = 1,
                    ),
                  ],
                );
                return MaterialApp(
                  theme: clientTheme(brightness, config),
                  home: Scaffold(
                    body: horizontal ? null : Row(children: [navigation]),
                    bottomNavigationBar: horizontal ? navigation : null,
                  ),
                );
              },
            ),
          );
          await tester.pumpAndSettle();
          final textEntry = find.byKey(const ValueKey('navigation-text'));
          final fallback = find.descendant(
            of: textEntry,
            matching: find.text('笔'),
          );
          expect(fallback, findsOneWidget);
          if (horizontal) expect(tester.getSize(textEntry).width, 72);
          await tester.tap(find.byKey(const ValueKey('navigation-icon')));
          await tester.pumpAndSettle();
          final iconEntry = find.byKey(const ValueKey('navigation-icon'));
          final icon = find.descendant(
            of: iconEntry,
            matching: find.byType(Icon),
          );
          final label = find.descendant(
            of: iconEntry,
            matching: find.text('Tools'),
          );
          final theme = Theme.of(tester.element(label));
          expect(
            IconTheme.of(tester.element(icon)).color,
            config.resolve(theme.brightness).highlight(theme),
          );
          expect(
            DefaultTextStyle.of(tester.element(label)).style.color,
            config.resolve(theme.brightness).highlight(theme),
          );
          await tester.tap(textEntry);
          await tester.pumpAndSettle();
          expect(
            DefaultTextStyle.of(tester.element(fallback)).style.color,
            config.resolve(theme.brightness).highlight(theme),
          );
          final circle =
              tester
                      .widget<Container>(
                        find
                            .ancestor(
                              of: fallback,
                              matching: find.byType(Container),
                            )
                            .first,
                      )
                      .decoration
                  as BoxDecoration;
          expect(circle.shape, BoxShape.circle);
          expect(circle.color, isNull);
          expect(
            (circle.border! as Border).top.color,
            config.resolve(theme.brightness).highlight(theme),
          );
          expect(tester.takeException(), isNull);
        }
      }
      expect(navigationIconText('👩‍💻 Tools'), '👩‍💻');
      expect(navigationIconText('你好'), '你');
      expect(navigationIconText(''), '?');
      for (final hidden in ['\u200b', '\ufeff', '\u202e', '\u2066', '\u0000']) {
        expect(
          () => NavigationItem(
            id: 'hidden',
            label: 'Tool${hidden}name',
            onPressed: () {},
          ),
          throwsFormatException,
        );
        expect(
          () => ThemeDocument.read({'name': 'Theme${hidden}name'}),
          throwsFormatException,
        );
      }
      expect(displayTitle('👩‍💻 Tools'), '👩‍💻 Tools');
    },
  );
}
