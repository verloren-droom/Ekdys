import 'dart:convert';
import 'dart:io';

import 'package:ekdys_client/theme/client_material_app.dart';
import 'package:ekdys_client/theme/theme.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_files.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final tidal = ThemePackage.json(File('themes/tidal.json').readAsStringSync());

  test(
    'portable theme keeps aliases and layers through edits and reimport',
    () async {
      final library = ThemeLibrary();
      addTearDown(library.dispose);
      final document = tidal.config;
      final source = document.toJson();
      expect(() => source['name'] = 'unsafe', throwsUnsupportedError);
      expect(() => source['tokens']['sea'] = '#FFFFFF', throwsUnsupportedError);
      expect(
        () => source['light']['backdrop']['gradient'][0] = '#FFFFFF',
        throwsUnsupportedError,
      );
      final shuffled = Map.fromEntries(source.entries.toList().reversed);
      await library.importPackages([
        tidal,
        ThemePackage.json(jsonEncode(shuffled)),
      ]);
      expect(library.themes, hasLength(2));
      await library.apply(1);
      final edit = ThemeDraft(library.active)
          .withVariable('radius', 21, Brightness.light);
      expect(
        () => edit.withVariable('radius', 25, Brightness.light),
        throwsFormatException,
      );
      expect(edit.preview(Brightness.light).navigation.radius, 21);
      expect(document.resolve(Brightness.light).navigation.radius, 14);
      edit.layer = 'compact';
      edit.set('controls.inputs.radius', 6);
      expect(
        edit.preview(Brightness.dark).controls['inputs'].number('radius'),
        6,
      );
      edit.set('controls.inputs.radius', null);
      expect(
        edit.preview(Brightness.dark).controls['inputs'].number('radius'),
        12,
      );
      expect(edit.value('controls'), isNull);
      final draft = edit.withVariable('corner.card', 13, Brightness.light);
      await library.save(
        library.selected,
        ThemePackage.edited(draft.build('Ocean')),
      );
      final bytes = await library.export(library.selected);
      final exported = await readThemeBytes('Arbitrary name.JSON', bytes);
      expect(exported.config.toJson(), library.active.toJson());
      expect(exported.config.toJson()['styles'], source['styles']);
      expect(exported.config.toJson()['seedColor'], '{sea}');
      final normal = exported.config.resolve(Brightness.light);
      final compact = exported.config.resolve(Brightness.dark, compact: true);
      final combined = exported.config.resolve(
        Brightness.dark,
        compact: true,
        highContrast: true,
      );
      expect(normal.controls['buttons'].number('radius'), 21);
      expect(normal.backdrop.gradient!.colors, hasLength(3));
      expect(compact.seedColor, const Color(0xff7bdad9));
      expect(combined.palette['primary'], const Color(0xffa8fffd));
      expect(
        combined.controls['filledButtons'].color('background'),
        combined.palette['primary'],
      );
      expect(combined.controls['cards'].number('radius'), 13);
      expect(combined.backdrop.gradient, isNull);
      expect(combined.layout.pageInset, 12);
      expect(combined.typography.titleWeight, FontWeight.w600);
      expect(combined.variables['corner.card'], 13);
      expect(
        () => combined.variables['sea'] = '#000000',
        throwsUnsupportedError,
      );
    },
  );

  test(
    'draft preserves individual gradient references and literal font names',
    () {
      final source = {
        'name': 'Ink',
        'tokens': {'ink': '#222222', 'tone': '{ink}'},
        'backdrop': {
          'gradient': ['{tone}', '#CCCCCC', '#FFFFFF'],
        },
        'light': {'fontScale': 1.1},
        'dark': {
          'tokens': {'ink': '#AAAAAA'},
        },
      };
      final document = ThemeDocument.read(source);
      (source['tokens']! as Map)['ink'] = '#FF0000';
      final edit = ThemeDraft(document);
      edit.set(edit.field('fontScale', Brightness.light), 1.2);
      edit.set('fontFamily', '{literal}');
      expect(edit.preview(Brightness.light).fontFamily, '{literal}');
      expect(edit.preview(Brightness.light).fontScale, 1.2);
      expect(edit.preview(Brightness.dark).fontScale, 1);
      edit.layer = 'compact';
      edit.set(
        'dark.backdrop.gradient',
        edit.gradientStops(Brightness.dark)..[2] = '#001133',
      );
      final saved = edit.build('Graphite');
      expect(saved.toJson()['compact']['dark']['backdrop']['gradient'], [
        '{tone}',
        '#CCCCCC',
        '#001133',
      ]);
      expect(
        saved
            .resolve(Brightness.dark, compact: true)
            .backdrop
            .gradient!
            .colors
            .first,
        const Color(0xffaaaaaa),
      );
      expect(
        saved.resolve(Brightness.light).backdrop.gradient!.colors.first,
        const Color(0xff222222),
      );
    },
  );

  test('reset checks inherited values before changing the draft', () {
    final draft = ThemeDraft(
      ThemeDocument.read({
        'name': 'Layered',
        'fontScale': 9,
        'light': {'fontScale': 1.1},
        'dark': {'fontScale': 1.2},
      }),
    );
    expect(() => draft.set('light.fontScale', null), throwsFormatException);
    expect(draft.preview(Brightness.light).fontScale, 1.1);
    final stops = ['#112233', '#DDCCBB'];
    draft.set('light.backdrop.gradient', stops);
    stops[0] = 'invalid';
    expect(draft.gradientStops(Brightness.light).first, '#112233');
    expect(
      () => (draft.value('light.backdrop.gradient') as List).clear(),
      throwsUnsupportedError,
    );
  });

  test('all combinations are checked before importing or selecting an indexed theme', () async {
    for (final invalid in [
      {
        'tokens': {'a': '{b}', 'b': '{a}'},
      },
      {
        'tokens': {'missing': '{absent}'},
      },
      {
        'dark': {'fontScale': '#F1F1F1'},
      },
      {
        'compact': {
          'light': {
            'controls': {
              'filledButtons': {'height': 200},
            },
          },
        },
      },
      {
        'highContrast': {
          'dark': {
            'backdrop': {
              'gradient': ['#ABCDEF'],
            },
          },
        },
      },
      {'otherView': {}},
      {
        'tokens': {'space': 12},
        'compact': {
          'layout': {'sectionGap': '{space}'},
        },
        'highContrast': {
          'dark': {
            'tokens': {'space': 56},
          },
        },
      },
      {
        'typography': {
          'body': {'weight': 430},
        },
      },
    ]) {
      expect(
        () => ThemeDocument.read({'name': 'Fault', ...invalid}),
        throwsFormatException,
        reason: '$invalid',
      );
    }
    final store = await loadTestThemes(
      '{"active":0,"themes":[{"id":1,"theme":{"name":"Broken","dark":{"primary":"invalid"}}}]}',
    );
    addTearDown(store.dispose);
    expect(store.themes.last.name, 'Broken');
    await expectLater(store.apply(1), throwsFormatException);
    expect(store.activeId, 0);
    await store.remove(1);
    expect(store.themes, hasLength(1));
  });

  test(
    'a selection is invalidated even after returning to the original theme',
    () async {
      final library = ThemeLibrary(limits: const ThemeLimits(count: 1));
      addTearDown(library.dispose);
      final original = library.selected;
      await library.importPackages([tidal]);
      expect(library.canAdd, isFalse);
      await library.apply(1);
      await library.apply(0);
      await expectLater(
        library.save(original, ThemePackage.json('{"name":"stale"}')),
        throwsStateError,
      );
      await expectLater(library.export(original), throwsStateError);
      await expectLater(
        library.importPackages([ThemePackage.json('{"name":"extra"}')]),
        throwsFormatException,
      );
      expect(library.activeId, 0);
    },
  );

  test(
    'button variants, states and message contrast use the displayed colors',
    () {
      final doc = ThemeDocument.read({
        'name': 'Control contrast',
        'light': {'primary': '#FFFFFF', 'error': '#000000'},
        'controls': {
          'buttons': {'radius': 17},
          'filledButtons': {
            'background': '#FFFFFF',
            'hoverBackground': '#123456',
            'focusBackground': '#888888',
            'pressedBackground': '#111111',
            'disabledBackground': '#000000',
          },
          'outlinedButtons': {'radius': 1},
          'conversation': {'outgoingBackground': '#000000'},
        },
      });
      final theme = clientTheme(Brightness.light, doc);
      expect(theme.colorScheme.onPrimary, Colors.black);
      expect(theme.colorScheme.onError, Colors.white);
      final filled = theme.filledButtonTheme.style!;
      final outlined = theme.outlinedButtonTheme.style!;
      expect(filled.foregroundColor!.resolve({}), Colors.black);
      expect(
        filled.foregroundColor!.resolve({WidgetState.disabled}),
        Colors.white,
      );
      expect(
        filled.overlayColor!.resolve({WidgetState.hovered}),
        const Color(0xff123456),
      );
      expect(
        filled.overlayColor!.resolve({
          WidgetState.focused,
          WidgetState.hovered,
        }),
        const Color(0xff888888),
      );
      expect(
        filled.overlayColor!.resolve({
          WidgetState.focused,
          WidgetState.pressed,
        }),
        const Color(0xff111111),
      );
      expect(
        filled.overlayColor!.resolve({
          WidgetState.hovered,
          WidgetState.disabled,
        }),
        isNull,
      );
      expect(
        (filled.shape!.resolve({}) as RoundedRectangleBorder).borderRadius,
        BorderRadius.circular(17),
      );
      expect(
        (outlined.shape!.resolve({}) as RoundedRectangleBorder).borderRadius,
        BorderRadius.circular(1),
      );
      final bubble = doc.resolve(Brightness.light).controls['conversation'];
      expect(messageColors(bubble, theme.colorScheme, outgoing: true), (
        Colors.black,
        Colors.white,
      ));
    },
  );

  test(
    'a conversation keeps an explicit fill or exposes a visible backdrop',
    () {
      const colors = ColorScheme.light();
      expect(
        const ThemeAppearance().conversationBackground(colors),
        colors.surface,
      );
      expect(
        tidal.config.resolve(Brightness.light).conversationBackground(colors),
        Colors.transparent,
      );
      final doc = ThemeDocument.read({
        'name': 'Picture',
        'images': {'background': 'assets/sky.jpg'},
        'compact': {
          'backdrop': {'imageOpacity': 0},
        },
        'dark': {
          'controls': {
            'conversation': {'background': '#305966'},
          },
        },
      });
      expect(
        doc.resolve(Brightness.light).conversationBackground(colors),
        Colors.transparent,
      );
      expect(
        doc
            .resolve(Brightness.light, compact: true)
            .conversationBackground(colors),
        colors.surface,
      );
      expect(
        doc.resolve(Brightness.dark).conversationBackground(colors),
        const Color(0xff305966),
      );
    },
  );

  testWidgets(
    'localized sizes combine overall and role scales once, including buttons',
    (tester) async {
      final doc = ThemeDocument.read({
        'name': 'Type',
        'fontScale': 1.25,
        'typography': {
          'title': {'scale': 1.2, 'fontFamily': 'Example'},
          'body': {'scale': 1.1, 'height': 1.6},
          'label': {'scale': 0.9, 'weight': 600},
          'display': {'scale': 0.8},
          'headline': {'scale': 1.4},
        },
      });
      for (final locale in [const Locale('en'), const Locale('zh')]) {
        await tester.pumpWidget(
          ClientMaterialApp(
            document: doc,
            locale: locale,
            home: Scaffold(
              body: FilledButton(onPressed: () {}, child: const Text('Label')),
            ),
          ),
        );
        await tester.pumpAndSettle();
        final context = tester.element(find.text('Label'));
        final geometry = ThemeData().typography.geometryThemeFor(
          MaterialLocalizations.of(context).scriptCategory,
        );
        final theme = Theme.of(context);
        final text = theme.textTheme;
        for (final (base, applied, role) in [
          (geometry.titleMedium!, text.titleMedium!, 1.2),
          (geometry.bodySmall!, text.bodySmall!, 1.1),
          (geometry.displayLarge!, text.displayLarge!, 0.8),
          (geometry.headlineSmall!, text.headlineSmall!, 1.4),
          (geometry.labelLarge!, text.labelLarge!, 0.9),
          (geometry.labelLarge!, DefaultTextStyle.of(context).style, 0.9),
          (geometry.bodyLarge!, theme.primaryTextTheme.bodyLarge!, 1.1),
        ]) {
          expect(applied.fontSize, closeTo(base.fontSize! * 1.25 * role, 1e-6));
        }
        expect(text.titleMedium!.fontFamily, 'Example');
        expect(text.bodySmall!.height, 1.6);
        expect(text.labelLarge!.fontWeight, FontWeight.w600);
      }
    },
  );

  testWidgets(
    'windows resolve independently and reuse only the active combination',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1800, 820);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      Future<void> show(
        double width, {
        bool reduced = false,
        bool contrast = false,
        Brightness brightness = Brightness.light,
      }) async {
        await tester.pumpWidget(
          MediaQuery(
            data: MediaQueryData(
              platformBrightness: brightness,
              disableAnimations: reduced,
              highContrast: contrast,
            ),
            child: Directionality(
              textDirection: TextDirection.ltr,
              child: Row(
                children: [
                  for (final size in [width, 810.0])
                    SizedBox(
                      width: size,
                      child: ClientMaterialApp(
                        locale: const Locale('en'),
                        document: tidal.config,
                        home: const SizedBox(),
                      ),
                    ),
                ],
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
      }

      MaterialApp app(int index) =>
          tester.widget<MaterialApp>(find.byType(MaterialApp).at(index));
      ThemeAppearance appearance(int index) =>
          app(index).theme!.extension<ClientAppearance>()!.config;
      Duration animationDuration() => tester
          .widget<AnimatedTheme>(find.byType(AnimatedTheme).first)
          .duration;
      await show(430);
      expect(animationDuration(), kThemeAnimationDuration);
      final left = app(0).theme;
      final right = app(1).theme;
      expect(appearance(0).layout.pageInset, 12);
      expect(appearance(1).layout.pageInset, isNull);
      await show(700, reduced: true);
      expect(app(0).theme, same(left));
      expect(animationDuration(), Duration.zero);
      await show(wideViewWidth);
      expect(animationDuration(), kThemeAnimationDuration);
      expect(app(0).theme, isNot(same(left)));
      expect(app(1).theme, same(right));
      await show(320, brightness: Brightness.dark, contrast: true);
      expect(app(1).theme!.brightness, Brightness.dark);
      expect(appearance(0).seedColor, const Color(0xffa8fffd));
      expect(appearance(0).layout.pageInset, 12);
      expect(appearance(0).backdrop.gradient, isNull);
      expect(tester.takeException(), isNull);
    },
    variant: const TargetPlatformVariant({
      TargetPlatform.macOS,
      TargetPlatform.linux,
      TargetPlatform.windows,
      TargetPlatform.android,
      TargetPlatform.iOS,
    }),
  );
}
