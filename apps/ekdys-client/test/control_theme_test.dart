import 'package:ekdys_client/theme/client_material_app.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';

void main() {
  test('control themes merge light and dark overrides while empty values retain defaults', () {
    final config = ThemeDocument.read({
      'name': 'Controls',
      'controls': {
        'buttons': {
          'radius': 20,
          'height': 52,
          'background': '#008866',
          'hoverBackground': '#229977',
        },
        'cards': {'radius': 6, 'elevation': 2},
        'inputs': {'radius': 8, 'borderWidth': 2, 'focusedBorder': '#886600'},
        'menus': {'radius': 12, 'fontSize': 15},
        'dialogs': {'radius': 18, 'titleSize': 22},
        'chips': {'radius': 16, 'selectedBackground': '#CCDDEE'},
        'switches': {'activeTrack': '#007755'},
        'tooltips': {'radius': 8},
        'scrollbars': {'thickness': 8, 'thumbColor': '#889999'},
      },
      'dark': {
        'controls': {
          'buttons': {'background': '#225544', 'radius': ''},
        },
      },
    });
    expect(ThemeDocument.read(config.toJson()).toJson(), config.toJson());
    final light = clientTheme(Brightness.light, config);
    final dark = clientTheme(Brightness.dark, config);
    expect(
      light.filledButtonTheme.style!.backgroundColor!.resolve({}),
      const Color(0xff008866),
    );
    expect(
      dark.filledButtonTheme.style!.backgroundColor!.resolve({}),
      const Color(0xff225544),
    );
    expect(dark.filledButtonTheme.style!.minimumSize!.resolve({})!.height, 52);
    expect(
      (dark.filledButtonTheme.style!.shape!.resolve({})!
              as RoundedRectangleBorder)
          .borderRadius,
      BorderRadius.circular(20),
    );
    expect(
      light.filledButtonTheme.style!.overlayColor!.resolve({
        WidgetState.hovered,
      }),
      const Color(0xff229977),
    );
    expect(
      light.inputDecorationTheme.focusedBorder!.borderSide.color,
      const Color(0xff886600),
    );
    expect(light.cardTheme.elevation, 2);
    expect(light.menuButtonTheme.style!.textStyle!.resolve({})!.fontSize, 15);
    expect(light.dialogTheme.titleTextStyle!.fontSize, 22);
    expect(light.chipTheme.selectedColor, const Color(0xffccddee));
    expect(
      light.switchTheme.trackColor!.resolve({WidgetState.selected}),
      const Color(0xff007755),
    );
    expect(light.scrollbarTheme.thickness!.resolve({}), 8);
    final empty = ThemeDocument.read({
      'name': 'Empty',
      'controls': {
        'buttons': {'radius': null},
        'menus': '',
      },
    });
    expect(empty.resolve(Brightness.light).controls.isEmpty, isTrue);
    expect(
      ThemeDocument.read(empty.toJson())
          .resolve(Brightness.dark)
          .controls
          .isEmpty,
      isTrue,
    );
    expect(
      (clientTheme(
                Brightness.light,
                empty,
              ).filledButtonTheme.style!.shape!.resolve({})!
              as RoundedRectangleBorder)
          .borderRadius,
      BorderRadius.circular(10),
    );
  });

  test('control overrides reject behavior fields, unknown groups and unusable dimensions', () {
    for (final controls in [
      {
        'buttons': {'onPressed': 'delete'},
      },
      {'permissions': {}},
      {
        'buttons': {'height': 1},
      },
      {
        'buttons': {'radius': 1000},
      },
      {
        'inputs': {'borderWidth': -1},
      },
      {
        'dialogs': {'bodySize': 0},
      },
      {
        'switches': {'activeTrack': 'transparent'},
      },
      {
        'menus': {'fontSize': double.nan},
      },
      {
        'scrollbars': {'thickness': 0},
      },
    ]) {
      expect(
        () => ThemeDocument.read({'name': 'Invalid', 'controls': controls}),
        throwsFormatException,
      );
    }
    expect(
      () => ThemeDocument.read({'name': 'Old', 'buttonRadius': 10}),
      throwsFormatException,
    );
    expect(
      () => ThemeDocument.read({
        'name': 'Invalid',
        'dark': {
          'controls': {
            'buttons': {'height': 100},
          },
        },
      }),
      throwsFormatException,
    );
  });

  testWidgets(
    'localized controls keep their text roles across animated theme changes',
    (tester) async {
      final custom = ThemeDocument.read({
        'name': 'Profile',
        'fontScale': 1.1,
        'typography': {
          'label': {'weight': 600, 'letterSpacing': 0.6},
        },
        'controls': {
          'buttons': {'fontSize': 15, 'foreground': '#087F5B'},
          'menus': {'fontSize': 16, 'foreground': '#175544'},
          'dialogs': {'foreground': '#175544'},
          'chips': {'fontSize': 17},
          'inputs': {'labelSize': 18, 'hintColor': '#555555'},
          'tooltips': {'background': '#012345'},
        },
      });
      const buttons = ['Filled', 'Outlined', 'Text'];
      final home = Scaffold(
        body: SingleChildScrollView(
          child: Column(
            children: [
              FilledButton(onPressed: () {}, child: const Text('Filled')),
              OutlinedButton(onPressed: () {}, child: const Text('Outlined')),
              TextButton(onPressed: () {}, child: const Text('Text')),
              MenuBar(
                children: [
                  MenuItemButton(onPressed: () {}, child: const Text('Menu')),
                ],
              ),
              PopupMenuButton<int>(
                itemBuilder: (_) => const [
                  PopupMenuItem(value: 1, child: Text('Popup')),
                  PopupMenuItem(
                    value: 2,
                    enabled: false,
                    child: Text('Disabled'),
                  ),
                ],
                child: const Text('Open'),
              ),
              ChoiceChip(
                label: const Text('Choice'),
                selected: true,
                onSelected: (_) {},
              ),
              const TextField(
                decoration: InputDecoration(
                  labelText: 'Input',
                  hintText: 'Hint',
                ),
              ),
              const AlertDialog(title: Text('Title'), content: Text('Body')),
            ],
          ),
        ),
      );
      TextStyle style(String label) =>
          DefaultTextStyle.of(tester.element(find.text(label))).style;
      for (final locale in [const Locale('en'), const Locale('zh')]) {
        Future<void> show(ThemeDocument document) async {
          await tester.pumpWidget(
            ClientMaterialApp(home: home, locale: locale, document: document),
          );
          await tester.pump(const Duration(milliseconds: 70));
          expect(tester.takeException(), isNull);
        }

        await show(ThemeDocument.standard);
        await tester.pumpAndSettle();
        final original = style('Filled');
        await show(custom);
        await show(ThemeDocument.standard);
        await show(custom);
        await tester.pumpAndSettle();
        final theme = Theme.of(tester.element(find.text('Filled')));
        await tester.tap(find.text('Open'));
        await tester.pumpAndSettle();
        expect(style('Popup').color, const Color(0xff175544));
        expect(style('Disabled').color, isNot(style('Popup').color));
        for (final label in [...buttons, 'Menu', 'Popup', 'Choice']) {
          final current = style(label);
          expect(current.inherit, original.inherit, reason: label);
          expect(current.fontWeight, FontWeight.w600, reason: label);
          expect(current.letterSpacing, 0.6, reason: label);
          expect(current.fontSize, switch (label) {
            'Menu' || 'Popup' => 16,
            'Choice' => 17,
            _ => 15,
          }, reason: label);
        }
        expect(
          style('Title').fontSize,
          theme.textTheme.headlineSmall!.fontSize,
        );
        expect(style('Body').fontSize, theme.textTheme.bodyMedium!.fontSize);
        expect(theme.tooltipTheme.textStyle!.color, Colors.white);
        await tester.tap(find.text('Popup'));
        await tester.pumpAndSettle();
        await show(ThemeDocument.standard);
        await tester.pumpAndSettle();
        for (final label in buttons) {
          expect(style(label).fontSize, original.fontSize);
        }
        expect(tester.takeException(), isNull);
      }
    },
  );

  testWidgets(
    'shared control styling renders a narrow settings surface without overflow',
    (tester) async {
      tester.view.physicalSize = const Size(360, 800);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final config = ThemeDocument.read({
        'name': 'Compact',
        'controls': {
          'buttons': {'radius': 24, 'paddingHorizontal': 12},
          'inputs': {'radius': 16, 'background': '#EEF4F2'},
          'cards': {'radius': 20},
          'chips': {'radius': 14},
        },
      });
      await tester.pumpWidget(
        MaterialApp(
          theme: clientTheme(Brightness.light, config),
          home: Scaffold(
            body: SingleChildScrollView(
              child: Card(
                child: Padding(
                  padding: const EdgeInsets.all(16),
                  child: Column(
                    children: [
                      TextField(
                        decoration: const InputDecoration(labelText: 'Name'),
                      ),
                      FilledButton(
                        onPressed: () {},
                        child: const Text('Apply'),
                      ),
                      OutlinedButton(
                        onPressed: () {},
                        child: const Text('Import'),
                      ),
                      ChoiceChip(label: const Text('System'), selected: true),
                      Switch(value: true, onChanged: (_) {}),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(find.text('Apply'), findsOneWidget);
    },
  );
}
