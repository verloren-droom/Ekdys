import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:ekdys_client/platform/client_installation.dart';
import 'package:ekdys_client/platform/theme_asset_store.dart';
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/client_material_app.dart';
import 'package:ekdys_client/theme/theme.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:ekdys_client/updates/client_updates.dart';
import 'package:ekdys_client/widgets/settings/settings_panel.dart';
import 'package:ekdys_client/widgets/settings/theme_control_fields.dart';
import 'package:ekdys_client/widgets/settings/theme_panel.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';
import 'support/widget_screenshots.dart';

Finder key(String id) => find.byKey(
  id == 'edit-scroll'
      ? const PageStorageKey<String>('theme-edit-scroll')
      : ValueKey('theme-$id'),
);

Future<void> tap(WidgetTester tester, String id) async {
  final target = key(id);
  await tester.ensureVisible(target);
  await tester.pumpAndSettle();
  await tester.tap(target);
  await tester.pumpAndSettle();
}

Future<GlobalKey> open(
  WidgetTester tester,
  ThemeLibrary library, {
  Size size = const Size(1180, 820),
  Locale locale = const Locale('en'),
  double scale = 1,
  bool full = false,
}) async {
  tester.view.devicePixelRatio = 1;
  tester.view.physicalSize = size;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  final frame = GlobalKey();
  final prefs = PresentationPreferences();
  addTearDown(prefs.dispose);
  final updates = ClientUpdates();
  addTearDown(updates.dispose);
  final info = full ? loadClientBuildInfo() : null;
  await loadScreenshotFonts(tester);
  final base = screenshotDirectory.isEmpty
      ? ThemeDocument.standard
      : ThemeDocument.read({'name': 'Preview', 'fontFamily': 'Preview'});
  await tester.pumpWidget(
    ListenableBuilder(
      listenable: library,
      builder: (_, _) => ClientMaterialApp(
        document: library.activeId == 0 ? base : library.active,
        locale: locale,
        builder: (context, child) => MediaQuery(
          data: MediaQuery.of(context)
              .copyWith(textScaler: TextScaler.linear(scale)),
          child: RepaintBoundary(key: frame, child: child!),
        ),
        home: Scaffold(
          body: full
              ? SettingsPanel(
                  strings: ClientStrings.resolve(locale),
                  preferences: prefs,
                  theme: ThemeMode.system,
                  onTheme: prefs.selectThemeMode,
                  onLanguage: prefs.selectLanguage,
                  themes: library,
                  buildInfo: info,
                  updates: updates,
                )
              : SingleChildScrollView(
                  padding: const EdgeInsets.all(16),
                  child: ThemePanel(
                    strings: ClientStrings.resolve(locale),
                    library: library,
                  ),
                ),
        ),
      ),
    ),
  );
  await tester.pumpAndSettle();
  final gear = key('customize');
  expect(
    find.descendant(of: gear, matching: find.byIcon(Icons.settings_outlined)),
    findsOneWidget,
  );
  final label = find.text(ClientStrings.resolve(locale).customThemes);
  final button = tester.getRect(gear);
  final title = tester.getRect(label);
  expect(button.left, closeTo(title.right, 1));
  expect(button.center.dy, closeTo(title.center.dy, 1));
  expect(button.right, lessThanOrEqualTo(size.width));
  expect(button.width, greaterThanOrEqualTo(44));
  expect(
    find.byTooltip(ClientStrings.resolve(locale).themeCustomize),
    findsOneWidget,
  );
  await captureWidgetScreenshot(
    tester,
    frame,
    full
        ? 'theme-settings-${size.width.toInt()}'
        : 'theme-entry-${size.width.toInt()}',
  );
  await tap(tester, 'customize');
  return frame;
}

void main() {
  if (screenshotDirectory.isNotEmpty) ScreenshotTestBinding();
  testWidgets(
    'draft preview is isolated, cancellable and keeps untouched layers on save',
    (tester) async {
      var writes = 0;
      var saved = '';
      final library = ThemeLibrary(
        persist: (value) async {
          writes++;
          saved = value;
        },
      );
      addTearDown(library.dispose);
      final frame = await open(tester, library);
      final preview = key('preview');
      expect(preview, findsNothing);
      await captureWidgetScreenshot(tester, frame, 'theme-desktop');
      final s = ClientStrings.resolve(const Locale('en'));
      expect(find.text(s.themeLayerHint), findsNothing);
      expect(find.text(s.themeLightDarkHint), findsNothing);
      await tester.tap(find.byTooltip(s.themeLayerHint));
      await tester.pumpAndSettle();
      expect(find.text(s.themeLayerHint), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(find.text(s.themeLayerHint), findsNothing);
      expect(writes, 0);
      await tap(tester, 'swatch-#237657');
      expect(preview, findsNothing);
      await tap(tester, 'toggle-preview');
      expect(key('name'), findsOneWidget);
      expect(
        ClientAppearance.of(tester.element(preview)).seedColor,
        const Color(0xff237657),
      );
      expect(library.activeId, 0);
      expect(writes, 0);
      tester.widget<CustomScrollView>(key('edit-scroll')).controller!.jumpTo(0);
      await tester.pumpAndSettle();
      await captureWidgetScreenshot(tester, frame, 'theme-desktop-preview');
      await tap(tester, 'toggle-preview');
      expect(preview, findsNothing);
      await tap(tester, 'toggle-preview');
      await tap(tester, 'cancel');
      expect(writes, 0);
      await tap(tester, 'customize');
      expect(preview, findsNothing);
      await tester.enterText(key('name'), 'Meadow');
      await tap(tester, 'preview-dark');
      await tap(tester, 'color-dark.primary');
      await tester.enterText(key('color-hex'), '#12');
      await tester.pump();
      expect(
        tester.widget<FilledButton>(key('color-confirm')).onPressed,
        isNull,
      );
      await tester.enterText(key('color-hex'), 'AABBCC');
      await tester.pump();
      await tap(tester, 'color-confirm');
      await tap(tester, 'toggle-preview');
      expect(
        Theme.of(tester.element(preview)).colorScheme.primary,
        const Color(0xffaabbcc),
      );
      await tap(tester, 'layer-compact');
      await tap(tester, 'section-layout');
      expect(find.byTooltip(s.themeLightDarkHint), findsNothing);
      tester.widget<Slider>(key('slider-controls.cards.radius')).onChanged!(28);
      await tester.pumpAndSettle();
      await tap(tester, 'save');
      expect(writes, 1);
      expect(library.activeId, 1);
      expect(library.themes.first.config, ThemeDocument.standard);
      final restored = await loadTestThemes(saved);
      addTearDown(restored.dispose);
      expect(restored.active.name, 'Meadow');
      expect(
        restored.active.resolve(Brightness.light).palette['primary'],
        isNull,
      );
      expect(
        restored.active.resolve(Brightness.dark).palette['primary'],
        const Color(0xffaabbcc),
      );
      expect(
        restored.active
            .resolve(Brightness.light)
            .controls['cards']
            .number('radius'),
        isNull,
      );
      expect(
        restored.active
            .resolve(Brightness.dark, compact: true)
            .controls['cards']
            .number('radius'),
        28,
      );
      await tap(tester, 'customize');
      await tester.enterText(key('name'), 'Meadow 2');
      await tap(tester, 'save-copy');
      expect(library.activeId, 2);
      expect(library.themes[1].config.name, 'Meadow');
      expect(library.active.name, 'Meadow 2');
      expect(writes, 2);
      await tap(tester, 'customize');
      await tester.enterText(key('name'), 'Meadow updated');
      await tap(tester, 'save');
      expect(library.activeId, 2);
      expect(library.themes, hasLength(3));
      expect(library.active.name, 'Meadow updated');
      expect(writes, 3);
      await tap(tester, 'customize');
      await tap(tester, 'save-copy');
      expect(library.active.name, 'Meadow updated (2)');
      expect(library.availableName(library.active.name), 'Meadow updated (3)');
      expect(writes, 4);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'narrow view and large Chinese text keep every editor section accessible',
    (tester) async {
      final library = ThemeLibrary();
      addTearDown(library.dispose);
      final frame = await open(
        tester,
        library,
        size: const Size(320, 640),
        locale: const Locale('zh'),
        scale: 1.5,
      );
      await captureWidgetScreenshot(tester, frame, 'theme-narrow');
      expect(key('name').hitTestable(), findsOneWidget);
      expect(key('preview'), findsNothing);
      final scroll = tester
          .widget<CustomScrollView>(key('edit-scroll'))
          .controller!;
      scroll.jumpTo(120);
      await tester.pumpAndSettle();
      await tap(tester, 'toggle-preview');
      expect(key('name'), findsNothing);
      await tap(tester, 'preview-dark');
      expect(
        Theme.of(tester.element(key('preview'))).brightness,
        Brightness.dark,
      );
      await captureWidgetScreenshot(tester, frame, 'theme-narrow-preview');
      await tap(tester, 'preview-light');
      await tap(tester, 'toggle-preview');
      expect(key('preview'), findsNothing);
      expect(scroll.offset, 120);
      for (final section in [
        'type',
        'layout',
        'backdrop',
        'motion',
        'colors',
      ]) {
        await tap(tester, 'section-$section');
        expect(tester.takeException(), isNull);
        if (section == 'backdrop') {
          await tap(tester, 'gradient');
          expect(key('slider-light.backdrop.angle'), findsOneWidget);
        }
      }
      await tester.enterText(key('name'), '   ');
      await tap(tester, 'save');
      expect(library.activeId, 0);
      expect(
        find.text(ClientStrings.resolve(const Locale('zh')).themeNameInvalid),
        findsOneWidget,
      );
      await tap(tester, 'reset-edit');
      await tap(tester, 'save');
      expect(library.active.name, '我的主题');
      expect(
        library.active.resolve(Brightness.light).backdrop.gradient,
        isNull,
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a theme file exposes editable variables and preserves shared references',
    (tester) async {
      final library = ThemeLibrary();
      addTearDown(library.dispose);
      await library.importPackages([
        ThemePackage.json(File('themes/tidal.json').readAsStringSync()),
      ]);
      await library.apply(1);
      final frame = await open(
        tester,
        library,
        locale: const Locale('zh'),
        full: true,
      );
      await captureWidgetScreenshot(tester, frame, 'theme-tidal');
      await tap(tester, 'section-variables');
      await tap(tester, 'toggle-preview');
      await tester.drag(key('edit-scroll'), const Offset(0, -220));
      await tester.pumpAndSettle();
      await tap(tester, 'variable-radius');
      await tester.enterText(key('variable-input'), '31');
      await tap(tester, 'value-confirm');
      expect(key('variable-input'), findsOneWidget);
      await tester.enterText(key('variable-input'), '16');
      await tap(tester, 'value-confirm');
      expect(
        ClientAppearance.of(tester.element(key('preview'))).navigation.radius,
        16,
      );
      expect(library.active.resolve(Brightness.light).navigation.radius, 14);
      await tap(tester, 'variable-sea');
      await tester.enterText(key('color-hex'), '#145B71');
      await tap(tester, 'color-confirm');
      await captureWidgetScreenshot(tester, frame, 'theme-variables');
      await tap(tester, 'save');
      expect(library.active.toJson()['tokens']['radius'], 16);
      expect(library.active.toJson()['tokens']['sea'], '#145B71');
      expect(library.active.toJson()['seedColor'], '{sea}');
      expect(
        library.active.resolve(Brightness.dark).seedColor,
        const Color(0xff7bdad9),
      );
      expect(tester.takeException(), isNull);
    },
  );

  test('every supported control and field has a localized editor label', () {
    for (final locale in ClientStrings.supportedLocales) {
      final strings = ClientStrings.resolve(locale);
      final fields = {
        ...themeControlFields.keys,
        for (final group in themeControlFields.values) ...group,
      };
      for (final name in fields) {
        expect(themeControlLabel(strings, name), isNotEmpty, reason: name);
      }
      expect(fields, containsAll(themeControlRanges.keys));
    }
  });

  testWidgets(
    'control groups limit numeric edits, reset overrides and preserve other modes',
    (tester) async {
      final library = ThemeLibrary();
      addTearDown(library.dispose);
      final frame = await open(tester, library, locale: const Locale('zh'));
      await tap(tester, 'section-controls');
      await tap(tester, 'control-group');
      await tap(tester, 'group-outlinedButtons');
      const group = 'light.controls.outlinedButtons';
      await tap(tester, 'number-$group.radius');
      await tester.enterText(key('control-input'), '33');
      await tap(tester, 'value-confirm');
      expect(key('control-input'), findsOneWidget);
      await tester.enterText(key('control-input'), '18,5');
      await tap(tester, 'value-confirm');
      expect(key('control-input'), findsNothing);
      await tap(tester, 'color-$group.background');
      await tester.enterText(key('color-hex'), '#264871');
      await tap(tester, 'color-confirm');
      await tap(tester, 'reset-$group.background');
      expect(key('preview'), findsNothing);
      await tap(tester, 'toggle-preview');
      final style = Theme.of(tester.element(key('preview')))
          .outlinedButtonTheme
          .style!;
      expect(
        (style.shape!.resolve({}) as RoundedRectangleBorder).borderRadius,
        BorderRadius.circular(18.5),
      );
      expect(style.backgroundColor!.resolve({}), isNull);
      expect(
        find.descendant(
          of: key('preview'),
          matching: find.byType(OutlinedButton),
        ),
        findsOneWidget,
      );
      if (screenshotDirectory.isNotEmpty) {
        final scroll = key('edit-scroll');
        final controller = tester.widget<CustomScrollView>(scroll).controller!;
        controller.jumpTo(0);
        await tester.pumpAndSettle();
        final top = tester.getTopLeft(key('control-group')).dy;
        controller.jumpTo(top - tester.getTopLeft(scroll).dy - 14);
        await tester.pumpAndSettle();
        await captureWidgetScreenshot(tester, frame, 'theme-controls');
      }
      await tap(tester, 'save');
      expect(
        library.active
            .resolve(Brightness.light)
            .controls['outlinedButtons']
            .number('radius'),
        18.5,
      );
      expect(library.active.resolve(Brightness.dark).controls.isEmpty, isTrue);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a short window keeps the preview toggle and draft available, even with a keyboard',
    (tester) async {
      final library = ThemeLibrary();
      addTearDown(library.dispose);
      final frame = await open(
        tester,
        library,
        size: const Size(568, 240),
        locale: const Locale('zh'),
        scale: 1.3,
      );
      expect(key('preview'), findsNothing);
      await tester.enterText(key('name'), '浅滩');
      tester.view.viewInsets = const FakeViewPadding(bottom: 108);
      addTearDown(tester.view.resetViewInsets);
      await tester.pumpAndSettle();
      expect(key('toggle-preview').hitTestable(), findsOneWidget);
      await tap(tester, 'toggle-preview');
      expect(key('preview'), findsOneWidget);
      tester.view.resetViewInsets();
      await tester.pumpAndSettle();
      await captureWidgetScreenshot(tester, frame, 'theme-landscape');
      await tap(tester, 'toggle-preview');
      expect(tester.widget<TextField>(key('name')).controller!.text, '浅滩');
      expect(key('preview'), findsNothing);
      await tap(tester, 'save');
      expect(library.active.name, '浅滩');
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a gradient edit preserves the imported color references and unaffected modes',
    (tester) async {
      final library = ThemeLibrary();
      addTearDown(library.dispose);
      await library.importPackages([
        ThemePackage.json(
          jsonEncode({
            'name': 'Ocean',
            'tokens': {'foam': '#C5F3EF'},
            'backdrop': {
              'gradient': ['{foam}', '#0AAABA', '#FFFFFF'],
            },
          }),
        ),
      ]);
      await library.apply(1);
      await open(tester, library);
      await tap(tester, 'section-backdrop');
      await tap(tester, 'gradient-add');
      await tap(tester, 'color-light.backdrop.gradient.1');
      await tester.enterText(key('color-hex'), '#06747B');
      await tap(tester, 'color-confirm');
      await tap(tester, 'gradient-remove-2');
      await tap(tester, 'save');
      final definition = library.active.toJson();
      expect(definition['light']['backdrop']['gradient'], [
        '{foam}',
        '#06747B',
        '#FFFFFF',
      ]);
      expect(definition['backdrop']['gradient'], [
        '{foam}',
        '#0AAABA',
        '#FFFFFF',
      ]);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a color edit conflicting with a numeric alias keeps the previous draft',
    (tester) async {
      final library = ThemeLibrary();
      addTearDown(library.dispose);
      await library.importPackages([
        ThemePackage.json(
          jsonEncode({
            'name': 'Mixed roles',
            'tokens': {'use': '{target}', 'target': 15},
            'light': {
              'tokens': {'target': '#111122'},
              'primary': '{use}',
            },
            'dark': {
              'layout': {'sectionInset': '{use}'},
            },
          }),
        ),
      ]);
      await library.apply(1);
      await open(tester, library);
      await tap(tester, 'section-variables');
      await tap(tester, 'variable-use');
      await tester.enterText(key('color-hex'), '#FF4466');
      await tap(tester, 'color-confirm');
      expect(
        find.text(
          ClientStrings.resolve(const Locale('en')).themeVariableInvalid,
        ),
        findsOneWidget,
      );
      await tap(tester, 'save');
      expect(library.active.toJson()['tokens']['use'], '{target}');
      expect(library.active.resolve(Brightness.dark).layout.sectionInset, 15);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a narrow preview remains usable at the largest supported spacing',
    (tester) async {
      final library = ThemeLibrary(
        limits: const ThemeLimits(imageBytes: 0),
        assets: ThemeAssetStore(Directory.systemTemp),
      );
      addTearDown(library.dispose);
      await library.importPackages([
        ThemePackage.json(
          jsonEncode({
            'name': 'Large',
            'layout': {'pageInset': 48, 'sectionInset': 36, 'sectionGap': 32},
            'controls': {
              'buttons': {'paddingHorizontal': 32, 'paddingVertical': 24},
              'inputs': {'paddingHorizontal': 32},
            },
            'fontScale': 1.4,
          }),
        ),
      ]);
      await library.apply(1);
      final frame = await open(
        tester,
        library,
        size: const Size(320, 640),
        locale: const Locale('zh'),
        scale: 1.5,
        full: true,
      );
      await tap(tester, 'toggle-preview');
      await captureWidgetScreenshot(tester, frame, 'theme-spacing');
      expect(key('preview'), findsOneWidget);
      expect(
        find.byTooltip(
          ClientStrings.resolve(const Locale('zh')).themeHidePreview,
        ),
        findsOneWidget,
      );
      expect(tester.takeException(), isNull);
      await tap(tester, 'toggle-preview');
      expect(key('name'), findsOneWidget);
      await tap(tester, 'section-backdrop');
      expect(key('image'), findsNothing);
      expect(key('gradient'), findsOneWidget);
      await tap(tester, 'cancel');
      await tap(tester, 'select');
      await tap(tester, 'option-0');
      expect(library.activeId, 0);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('a lost save reply reloads without replaying the edit', (
    tester,
  ) async {
    String? stored;
    var writes = 0;
    final library = await ThemeLibrary.load(
      read: () async => stored,
      persist: (value) async {
        writes++;
        stored = value;
        throw const ThemeWriteUnconfirmed();
      },
      assets: null,
    );
    addTearDown(library.dispose);
    await open(tester, library);
    await tester.enterText(key('name'), 'Confirmed');
    await tap(tester, 'save');
    expect(key('save'), findsNothing);
    expect(library.activeId, 0);
    await tap(tester, 'reconcile');
    expect(key('name'), findsNothing);
    expect(library.active.name, 'Confirmed');
    expect(writes, 1);
  });

  testWidgets('write failure leaves an editable draft and retry applies once', (
    tester,
  ) async {
    var fail = true;
    final library = ThemeLibrary(
      persist: (_) async {
        if (fail) throw StateError('storage_unavailable');
      },
    );
    addTearDown(library.dispose);
    await open(tester, library);
    await tester.enterText(key('name'), 'Iris');
    await tap(tester, 'toggle-preview');
    tester.view.physicalSize = const Size(380, 720);
    await tester.pumpAndSettle();
    expect(key('preview'), findsOneWidget);
    expect(key('name'), findsNothing);
    await tap(tester, 'toggle-preview');
    expect(key('preview'), findsNothing);
    expect(tester.widget<TextField>(key('name')).controller!.text, 'Iris');
    await tap(tester, 'save');
    expect(library.activeId, 0);
    expect(tester.widget<TextField>(key('name')).controller!.text, 'Iris');
    fail = false;
    await tap(tester, 'save');
    expect(library.active.name, 'Iris');
    expect(key('export'), findsOneWidget);
    expect(key('preview'), findsNothing);
  });

  testWidgets(
    'a picked picture is private to its preview until save and exports as ZIP',
    (tester) async {
      final directory = Directory.systemTemp.createTempSync('ekdys-edit-');
      addTearDown(() => directory.deleteSync(recursive: true));
      final library = ThemeLibrary(assets: ThemeAssetStore(directory));
      addTearDown(library.dispose);
      final bytes = File('../../tests/fixtures/client-ui/swatch.png')
          .readAsBytesSync();
      const channel = MethodChannel('app.ekdys/client');
      final messenger = tester.binding.defaultBinaryMessenger;
      Uint8List? exported;
      final calls = <String>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add(call.method);
        switch (call.method) {
          case 'selectLocalImage':
            expect(call.arguments, isFalse);
            return bytes;
          case 'chooseAttachmentDestination':
            expect(call.arguments, 'theme.zip');
            return 19;
          case 'writeAttachment':
            expect(call.arguments['token'], 19);
            exported = call.arguments['bytes'] as Uint8List;
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));

      Future<void> act(String id, bool Function() complete) async {
        await tester.ensureVisible(key(id));
        await tester.pumpAndSettle();
        await tester.runAsync(() async {
          await tester.tap(key(id));
          await tester.pump();
        });
        final elapsed = Stopwatch()..start();
        while (!complete() && elapsed.elapsed < const Duration(seconds: 5)) {
          await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 10)),
          );
          await tester.pump();
        }
        expect(complete(), isTrue, reason: id);
        await tester.pumpAndSettle();
      }

      Future<void> pick() async {
        await tap(tester, 'section-backdrop');
        await act(
          'image',
          () => key('slider-backdrop.imageOpacity').evaluate().isNotEmpty,
        );
        expect(key('preview'), findsNothing);
        expect(directory.listSync(), isEmpty);
      }

      await open(tester, library);
      await pick();
      final sample = find.descendant(
        of: key('preview'),
        matching: find.byType(RawImage),
      );
      await act(
        'toggle-preview',
        () => tester
            .widgetList<RawImage>(sample)
            .any((widget) => widget.image != null),
      );
      final image = tester.widget<RawImage>(sample).image!;
      expect(image.debugDisposed, isFalse);
      await tap(tester, 'toggle-preview');
      expect(image.debugDisposed, isTrue);
      await tap(tester, 'cancel');
      expect(library.active.images, isEmpty);
      expect(directory.listSync(), isEmpty);

      await tap(tester, 'customize');
      await pick();
      await act('save', () => library.activeId != 0);
      expect(directory.listSync(), hasLength(1));
      await act('export', () => exported != null);
      final restored = (await tester.runAsync(
        () => ThemePackage.zip(exported!),
      ))!;
      expect(restored.config.toJson(), library.active.toJson());
      expect(restored.images.values.single, bytes);
      expect(calls, [
        'selectLocalImage',
        'selectLocalImage',
        'chooseAttachmentDestination',
        'writeAttachment',
      ]);
    },
  );

  testWidgets(
    'mobile export chooses a destination, writes the selected theme and releases the grant',
    (tester) async {
      final library = ThemeLibrary();
      addTearDown(library.dispose);
      await open(tester, library);
      await tap(tester, 'save');
      const channel = MethodChannel('app.ekdys/client');
      final messenger = tester.binding.defaultBinaryMessenger;
      final calls = <String>[];
      String? json;
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add(call.method);
        switch (call.method) {
          case 'chooseAttachmentDestination':
            expect(call.arguments, 'theme.json');
            return 123;
          case 'writeAttachment':
            expect(call.arguments['token'], 123);
            json = utf8.decode(call.arguments['bytes'] as Uint8List);
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await tap(tester, 'export');
      expect(calls, ['chooseAttachmentDestination', 'writeAttachment']);
      expect(ThemePackage.json(json!).config.name, library.active.name);
    },
  );

  test('writes reject conflicting drafts, flush waits for the owner and disposal has no late notification', () async {
    final started = Completer<void>();
    final release = Completer<void>();
    final library = ThemeLibrary(
      persist: (_) async {
        started.complete();
        await release.future;
      },
    );
    final original = library.selected;
    final operation = library.save(
      original,
      ThemePackage.json('{"name":"New"}'),
    );
    await started.future;
    expect(library.busy, isTrue);
    await expectLater(library.apply(0), throwsStateError);
    await expectLater(
      library.save(original, ThemePackage.json('{"name":"Other"}')),
      throwsStateError,
    );
    var flushed = false;
    final flushing = library.flush().then((_) => flushed = true);
    await Future<void>.delayed(Duration.zero);
    expect(flushed, isFalse);
    library.dispose();
    release.complete();
    await operation;
    await flushing;
    expect(flushed, isTrue);
    await expectLater(
      library.save(original, ThemePackage.json('{"name":"Stale"}')),
      throwsStateError,
    );
  });
}
