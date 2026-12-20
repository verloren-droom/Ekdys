import 'package:material_ui/material_ui.dart';

import 'theme_config.dart';

/// Pick the higher contrast of black and white on an opaque background.
Color contrastingInk(Color background) =>
    background.computeLuminance() > 0.179 ? Colors.black : Colors.white;

Color? contrastForeground(Color? foreground, Color? background) =>
    foreground ?? (background == null ? null : contrastingInk(background));

(Color, Color) messageColors(
  ControlStyle style,
  ColorScheme colors, {
  required bool outgoing,
}) {
  final background = style.color(
    outgoing ? 'outgoingBackground' : 'incomingBackground',
  );
  final foreground = style.color(
    outgoing ? 'outgoingForeground' : 'incomingForeground',
  );
  return (
    background ??
        (outgoing ? colors.primaryContainer : colors.surfaceContainerHigh),
    contrastForeground(foreground, background) ??
        (outgoing ? colors.onPrimaryContainer : colors.onSurface),
  );
}

/// Disabled controls never inherit pointer feedback. An absent state property
/// is left to Material, so keyboard focus keeps its native indication.
WidgetStateProperty<Color?>? interactionColor(
  ControlStyle style,
  String suffix, {
  Color? idle,
  Color? disabled,
}) {
  final pressed = style.color('pressed$suffix');
  final focused = style.color('focus$suffix');
  final hovered = style.color('hover$suffix');
  if (idle == null &&
      disabled == null &&
      pressed == null &&
      focused == null &&
      hovered == null) {
    return null;
  }
  return WidgetStateProperty.resolveWith((states) {
    if (states.contains(WidgetState.disabled)) return disabled;
    if (pressed != null && states.contains(WidgetState.pressed)) return pressed;
    if (focused != null && states.contains(WidgetState.focused)) return focused;
    if (hovered != null && states.contains(WidgetState.hovered)) return hovered;
    return idle;
  });
}

/// Maps the validated appearance tokens to Flutter's existing control themes.
ThemeData applyControlThemes(
  ThemeData base,
  ControlAppearance controls,
  ScriptCategory script,
) {
  late final type = base.typography
      .geometryThemeFor(script)
      .merge(base.textTheme);
  final colors = base.colorScheme;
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
  TextStyle? text(
    ControlStyle style,
    TextStyle? Function(TextTheme) role, {
    String size = 'fontSize',
    Color? fallback,
  }) {
    final color = style.color('foreground') ?? fallback;
    final fontSize = style.number(size);
    if (color == null && fontSize == null) return null;
    return role(type)?.copyWith(color: color, fontSize: fontSize);
  }

  WidgetStateProperty<T?>? property<T>(T? value) =>
      value == null ? null : WidgetStatePropertyAll<T?>(value);

  ButtonStyle button(String group, {double? horizontal}) {
    final style = controls.effective(group);
    if (horizontal == null && style.isEmpty) return const ButtonStyle();
    // Without an explicit size, keep Material's localized labelLarge.
    final size = style.number('fontSize');
    final label = size == null
        ? null
        : type.labelLarge?.copyWith(fontSize: size);
    final outlined = group == 'outlinedButtons';
    final hasBorder =
        outlined ||
        style.color('border') != null ||
        style.number('borderWidth') != null;
    return ButtonStyle(
      backgroundColor: WidgetStateProperty.resolveWith(
        (states) => style.color(
          states.contains(WidgetState.disabled)
              ? 'disabledBackground'
              : 'background',
        ),
      ),
      foregroundColor: interactionColor(
        style,
        'Foreground',
        idle: contrastForeground(
          style.color('foreground'),
          style.color('background'),
        ),
        disabled: contrastForeground(
          style.color('disabledForeground'),
          style.color('disabledBackground'),
        ),
      ),
      overlayColor: interactionColor(style, 'Background'),
      textStyle: property(label),
      elevation: property(style.number('elevation')),
      minimumSize: property(Size(0, style.number('height') ?? 44)),
      shape: property(
        RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(style.number('radius') ?? 10),
        ),
      ),
      side: hasBorder ? property(border(style)) : null,
      padding: property(
        horizontal == null
            ? padding(style)
            : EdgeInsets.symmetric(
                horizontal: style.number('paddingHorizontal') ?? horizontal,
                vertical: style.number('paddingVertical') ?? 14,
              ),
      ),
    );
  }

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
  final menuLabel = text(menus, (t) => t.labelLarge);
  return base.copyWith(
    filledButtonTheme: FilledButtonThemeData(
      style: button('filledButtons', horizontal: 22),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: button('outlinedButtons', horizontal: 18),
    ),
    textButtonTheme: TextButtonThemeData(style: button('textButtons')),
    textSelectionTheme: TextSelectionThemeData(
      cursorColor: inputs.color('cursorColor'),
      selectionColor: inputs.color('selectionColor')?.withValues(alpha: 0.35),
      selectionHandleColor: inputs.color('cursorColor'),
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
      errorBorder: inputs.color('errorBorder') == null
          ? null
          : inputBorder.copyWith(
              borderSide: border(inputs)
                  .copyWith(color: inputs.color('errorBorder')),
            ),
      hoverColor: inputs.color('hoverBackground'),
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
        foregroundColor: interactionColor(
          menus,
          'Foreground',
          idle: menus.color('foreground'),
        ),
        textStyle: property(menuLabel),
        padding: property(padding(menus)),
      ),
    ),
    popupMenuTheme: PopupMenuThemeData(
      color: menus.color('background'),
      elevation: menus.number('elevation'),
      shape: menuShape,
      labelTextStyle: menuLabel == null
          ? null
          : WidgetStateProperty.resolveWith(
              (states) => states.contains(WidgetState.disabled)
                  ? menuLabel.copyWith(
                      color: colors.onSurface.withValues(alpha: 0.38),
                    )
                  : menuLabel,
            ),
    ),
    dialogTheme: DialogThemeData(
      backgroundColor: dialogs.color('background'),
      elevation: dialogs.number('elevation'),
      shape: dialogs.isEmpty ? null : shape(dialogs, 28),
      titleTextStyle: text(dialogs, (t) => t.headlineSmall, size: 'titleSize'),
      contentTextStyle: text(dialogs, (t) => t.bodyMedium, size: 'bodySize'),
    ),
    chipTheme: ChipThemeData(
      backgroundColor: chips.color('background'),
      selectedColor: chips.color('selectedBackground'),
      elevation: chips.number('elevation'),
      labelStyle: text(chips, (t) => t.labelLarge),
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
      textStyle: text(
        tooltips,
        (t) => t.bodyMedium,
        fallback: tooltips.isEmpty
            ? null
            : contrastForeground(null, tooltips.color('background')) ??
                  colors.onInverseSurface,
      ),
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
