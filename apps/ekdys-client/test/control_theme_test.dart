import 'package:ekdys_client/theme/theme.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  test('control themes merge light and dark overrides while empty values retain defaults', () {
    final config = ClientThemeConfig.read({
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
    expect(ClientThemeConfig.read(config.toJson()).toJson(), config.toJson());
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
    final empty = ClientThemeConfig.read({
      'name': 'Empty',
      'controls': {
        'buttons': {'radius': null},
        'menus': '',
      },
    });
    expect(empty.controls.isEmpty, isTrue);
    expect(empty.toJson().containsKey('controls'), isFalse);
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
        () => ClientThemeConfig.read({'name': 'Invalid', 'controls': controls}),
        throwsFormatException,
      );
    }
    expect(
      () => ClientThemeConfig.read({'name': 'Old', 'buttonRadius': 10}),
      throwsFormatException,
    );
    expect(
      () => ClientThemeConfig.read({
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
    'shared control styling renders a narrow settings surface without overflow',
    (tester) async {
      tester.view.physicalSize = const Size(360, 800);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final config = ClientThemeConfig.read({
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
