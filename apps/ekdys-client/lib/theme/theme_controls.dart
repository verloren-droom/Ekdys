import 'package:material_ui/material_ui.dart';

import 'theme_config.dart';

/// Maps the validated appearance tokens to Flutter's existing control themes.
ThemeData applyControlThemes(ThemeData base, ControlAppearance controls) {
  final colors = base.colorScheme;
  final buttons = controls['buttons'];
  final inputs = controls['inputs'];
  final cards = controls['cards'];
  final menus = controls['menus'];
  final dialogs = controls['dialogs'];
  final chips = controls['chips'];
  final switches = controls['switches'];
  final tooltips = controls['tooltips'];
  final scrollbars = controls['scrollbars'];

  BorderSide border(ControlStyle style) => BorderSide(
    color: style.color('border') ?? colors.outlineVariant,
    width: style.number('borderWidth') ?? 1,
  );
  RoundedRectangleBorder shape(ControlStyle style, double radius) =>
      RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(style.number('radius') ?? radius),
        side: border(style),
      );
  EdgeInsets? padding(ControlStyle style) =>
      style.number('paddingHorizontal') == null &&
          style.number('paddingVertical') == null
      ? null
      : EdgeInsets.symmetric(
          horizontal: style.number('paddingHorizontal') ?? 12,
          vertical: style.number('paddingVertical') ?? 8,
        );
  TextStyle? text(ControlStyle style, [String size = 'fontSize']) =>
      style.color('foreground') == null && style.number(size) == null
      ? null
      : TextStyle(
          color: style.color('foreground'),
          fontSize: style.number(size),
        );
  WidgetStateProperty<T?>? property<T>(T? value) =>
      value == null ? null : WidgetStatePropertyAll<T?>(value);

  final buttonShape = RoundedRectangleBorder(
    borderRadius: BorderRadius.circular(buttons.number('radius') ?? 10),
  );
  final buttonStyle =
      FilledButton.styleFrom(
        backgroundColor: buttons.color('background'),
        foregroundColor: buttons.color('foreground'),
        disabledBackgroundColor: buttons.color('disabledBackground'),
        disabledForegroundColor: buttons.color('disabledForeground'),
        textStyle: base.textTheme.labelLarge?.copyWith(
          fontSize: buttons.number('fontSize'),
        ),
        elevation: buttons.number('elevation'),
        minimumSize: Size(0, buttons.number('height') ?? 44),
        shape: buttonShape,
      ).copyWith(
        overlayColor:
            buttons.color('hoverBackground') == null &&
                buttons.color('pressedBackground') == null
            ? null
            : WidgetStateProperty.resolveWith((states) {
                if (states.contains(WidgetState.disabled)) return null;
                if (states.contains(WidgetState.pressed)) {
                  return buttons.color('pressedBackground');
                }
                if (states.contains(WidgetState.hovered)) {
                  return buttons.color('hoverBackground');
                }
                return null;
              }),
      );
  final inputBorder = OutlineInputBorder(
    borderRadius: BorderRadius.circular(inputs.number('radius') ?? 4),
    borderSide: border(inputs),
  );
  final menuShape =
      menus.number('radius') == null &&
          menus.color('border') == null &&
          menus.number('borderWidth') == null
      ? null
      : shape(menus, 4);
  return base.copyWith(
    filledButtonTheme: FilledButtonThemeData(
      style: buttonStyle.copyWith(
        padding: property(
          EdgeInsets.symmetric(
            horizontal: buttons.number('paddingHorizontal') ?? 22,
            vertical: buttons.number('paddingVertical') ?? 14,
          ),
        ),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: buttonStyle.copyWith(
        backgroundColor: property(buttons.color('background')),
        foregroundColor: property(buttons.color('foreground')),
        side: property(border(buttons)),
        padding: property(
          EdgeInsets.symmetric(
            horizontal: buttons.number('paddingHorizontal') ?? 18,
            vertical: buttons.number('paddingVertical') ?? 14,
          ),
        ),
      ),
    ),
    textButtonTheme: TextButtonThemeData(
      style: buttons.isEmpty
          ? ButtonStyle(textStyle: buttonStyle.textStyle)
          : buttonStyle.copyWith(
              backgroundColor: property(buttons.color('background')),
              foregroundColor: property(buttons.color('foreground')),
              padding: property(padding(buttons)),
            ),
    ),
    cardTheme: CardThemeData(
      margin: EdgeInsets.zero,
      elevation: cards.number('elevation') ?? 0,
      color: cards.color('background') ?? colors.surface,
      shape: shape(cards, 16),
    ),
    inputDecorationTheme: InputDecorationTheme(
      border: inputBorder,
      enabledBorder: inputs.isEmpty ? null : inputBorder,
      focusedBorder: inputs.isEmpty
          ? null
          : inputBorder.copyWith(
              borderSide: BorderSide(
                color: inputs.color('focusedBorder') ?? colors.primary,
                width: inputs.number('borderWidth') ?? 2,
              ),
            ),
      isDense: true,
      filled: inputs.color('background') == null ? null : true,
      fillColor: inputs.color('background'),
      labelStyle:
          inputs.color('labelColor') == null &&
              inputs.number('labelSize') == null
          ? null
          : TextStyle(
              color: inputs.color('labelColor'),
              fontSize: inputs.number('labelSize'),
            ),
      hintStyle: inputs.color('hintColor') == null
          ? null
          : TextStyle(color: inputs.color('hintColor')),
      contentPadding: padding(inputs),
    ),
    menuTheme: MenuThemeData(
      style: MenuStyle(
        backgroundColor: property(menus.color('background')),
        elevation: property(menus.number('elevation')),
        shape: property(menuShape),
        padding: property(padding(menus)),
      ),
    ),
    menuButtonTheme: MenuButtonThemeData(
      style: ButtonStyle(
        foregroundColor: property(menus.color('foreground')),
        textStyle: property(text(menus)),
        padding: property(padding(menus)),
      ),
    ),
    popupMenuTheme: PopupMenuThemeData(
      color: menus.color('background'),
      elevation: menus.number('elevation'),
      shape: menuShape,
      textStyle: text(menus),
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: dialogs.color('background'),
      elevation: dialogs.number('elevation'),
      shape: dialogs.isEmpty ? null : shape(dialogs, 28),
      titleTextStyle: text(dialogs, 'titleSize'),
      contentTextStyle: text(dialogs, 'bodySize'),
    ),
    chipTheme: ChipThemeData(
      backgroundColor: chips.color('background'),
      selectedColor: chips.color('selectedBackground'),
      elevation: chips.number('elevation'),
      labelStyle: text(chips),
      shape: chips.isEmpty ? null : shape(chips, 8),
      side: chips.isEmpty ? null : border(chips),
      padding: padding(chips),
    ),
    switchTheme: SwitchThemeData(
      trackColor:
          switches.color('activeTrack') == null &&
              switches.color('inactiveTrack') == null
          ? null
          : WidgetStateProperty.resolveWith(
              (states) => states.contains(WidgetState.disabled)
                  ? null
                  : switches.color(
                      states.contains(WidgetState.selected)
                          ? 'activeTrack'
                          : 'inactiveTrack',
                    ),
            ),
      thumbColor:
          switches.color('activeThumb') == null &&
              switches.color('inactiveThumb') == null
          ? null
          : WidgetStateProperty.resolveWith(
              (states) => states.contains(WidgetState.disabled)
                  ? null
                  : switches.color(
                      states.contains(WidgetState.selected)
                          ? 'activeThumb'
                          : 'inactiveThumb',
                    ),
            ),
      trackOutlineColor: property(switches.color('border')),
    ),
    tooltipTheme: TooltipThemeData(
      decoration: tooltips.isEmpty
          ? null
          : BoxDecoration(
              color: tooltips.color('background') ?? colors.inverseSurface,
              borderRadius: BorderRadius.circular(
                tooltips.number('radius') ?? 4,
              ),
            ),
      textStyle: text(tooltips),
      padding: padding(tooltips),
    ),
    scrollbarTheme: ScrollbarThemeData(
      radius: scrollbars.number('radius') == null
          ? null
          : Radius.circular(scrollbars.number('radius')!),
      thickness: property(scrollbars.number('thickness')),
      thumbColor: property(scrollbars.color('thumbColor')),
      trackColor: property(scrollbars.color('trackColor')),
      trackBorderColor: property(scrollbars.color('border')),
    ),
  );
}
