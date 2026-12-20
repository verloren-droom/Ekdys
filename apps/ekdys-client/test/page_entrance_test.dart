import 'dart:io';

import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:ekdys_client/widgets/page_entrance.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';

void main() {
  test('Forest imports and restores composed styles and page motion', () async {
    var saved = '';
    final library = ThemeLibrary(
      persist: (value) async {
        saved = value;
      },
    );
    addTearDown(library.dispose);
    await library.importPackages([
      ThemePackage.json(await File('themes/forest/theme.json').readAsString()),
    ]);
    await library.apply(1);
    final restored = await loadTestThemes(saved);
    addTearDown(restored.dispose);
    final theme = restored.active.resolve(Brightness.light);
    expect(restored.active.name, 'Forest');
    expect(theme.seedColor, theme.palette['highlight']);
    expect(theme.controls['buttons'].number('radius'), 12);
    expect(theme.controls['menus'].number('radius'), 12);
    expect(theme.pageMotion.durationMs, 180);
    expect(theme.pageMotion.offset.dy, 12);
    final curve = theme.pageMotion.curve;
    expect([curve.a, curve.b, curve.c, curve.d], [0.2, 0, 0.2, 1]);
  });

  test('tokens and control styles resolve in declared order with local and mode overrides', () {
    final config = ThemeDocument.read({
      'name': 'Example',
      'tokens': {'round': '{corner}', 'corner': 11, 'ink': '#789abc'},
      'styles': {
        'compact': {'radius': '{round}', 'foreground': '{ink}'},
        'larger': {'radius': 18},
      },
      'controls': {
        'buttons': {
          'use': ['compact', 'larger'],
          'foreground': '#112233',
        },
        'menus': {'use': 'compact'},
      },
      'dark': {
        'controls': {
          'buttons': {'radius': 9},
        },
      },
    });
    final light = config.resolve(Brightness.light);
    expect(light.controls['buttons'].number('radius'), 18);
    expect(
      light.controls['buttons'].color('foreground'),
      const Color(0xff112233),
    );
    expect(light.controls['menus'].number('radius'), 11);
    expect(
      config.resolve(Brightness.dark).controls['buttons'].number('radius'),
      9,
    );
  });

  test('invalid references, incompatible fields and excessive motion are rejected at import', () {
    for (final fields in <Map<String, dynamic>>[
      {
        'tokens': {'a': '{b}', 'b': '{a}'},
      },
      {
        'tokens': {'a': '{missing}'},
      },
      {
        'tokens': {'a': 'https://example.test/x'},
      },
      {
        'tokens': {for (var i = 0; i < 129; i++) 'a$i': i},
      },
      {
        'tokens': {'a': 100},
        'navigation': {'radius': '{a}'},
      },
      {
        'tokens': {'a': '#ababab'},
        'fontScale': '{a}',
      },
      {
        'styles': {
          'nested': {'use': 'other'},
        },
      },
      {
        'controls': {
          'buttons': {'use': 'missing'},
        },
      },
      {
        'styles': {
          'onlyInputs': {'hintColor': '#111111'},
        },
        'controls': {
          'buttons': {'use': 'onlyInputs'},
        },
      },
      {
        'pageMotion': {'durationMs': 301},
      },
      {
        'pageMotion': {
          'curve': [0, -0.5, 1, 0],
        },
      },
      {
        'pageMotion': {'scale': 2},
      },
      {
        'pageMotion': {'offsetX': 49},
      },
      {
        'pageMotion': {'url': 'remote'},
      },
    ]) {
      expect(
        () => ThemeDocument.read({'name': 'Bad', ...fields}),
        throwsFormatException,
      );
    }
  });

  testWidgets(
    'only incoming content animates and accessibility stops active motion',
    (tester) async {
      const motion = PageMotion(
        durationMs: 200,
        opacity: 0.4,
        offset: Offset(6, 12),
        scale: 0.97,
      );
      Future<void> show(
        ClientPage page, {
        bool reduced = false,
        PageMotion selected = motion,
      }) => tester.pumpWidget(
        MediaQuery(
          data: MediaQueryData(disableAnimations: reduced),
          child: Directionality(
            textDirection: TextDirection.ltr,
            child: PageEntrance(
              page: page,
              motion: selected,
              child: Text(page.name),
            ),
          ),
        ),
      );
      double opacity() => tester.widget<Opacity>(find.byType(Opacity)).opacity;
      await show(ClientPage.serverUsers);
      expect(opacity(), 1);
      await show(ClientPage.settings);
      expect(find.text(ClientPage.serverUsers.name), findsNothing);
      expect(opacity(), closeTo(0.4, 1e-8));
      final translated = tester
          .widgetList<Transform>(find.byType(Transform))
          .first;
      expect(translated.transform.getTranslation().y, 12);
      await tester.pump(const Duration(milliseconds: 100));
      expect(opacity(), inExclusiveRange(0.4, 1));
      await show(ClientPage.settings, reduced: true);
      expect(opacity(), 1);
      await show(ClientPage.account);
      expect(opacity(), closeTo(0.4, 1e-8));
      await tester.pumpAndSettle();
      expect(opacity(), 1);
      await show(
        ClientPage.settings,
        selected: const PageMotion(durationMs: 0),
      );
      expect(tester.binding.transientCallbackCount, 0);
    },
  );
}
