import 'package:material_ui/material_ui.dart' show Color;

import 'theme_reader.dart';

const _buttonFields = {
  'radius',
  'background',
  'foreground',
  'border',
  'borderWidth',
  'elevation',
  'fontSize',
  'height',
  'paddingHorizontal',
  'paddingVertical',
  'hoverBackground',
  'focusBackground',
  'pressedBackground',
  'hoverForeground',
  'focusForeground',
  'pressedForeground',
  'disabledBackground',
  'disabledForeground',
};
const themeControlFields = <String, Set<String>>{
  'buttons': _buttonFields,
  'filledButtons': _buttonFields,
  'outlinedButtons': _buttonFields,
  'textButtons': _buttonFields,
  'navigation': {
    'background',
    'foreground',
    'selectedBackground',
    'selectedForeground',
    'hoverBackground',
    'focusBackground',
    'pressedBackground',
    'hoverForeground',
    'focusForeground',
    'pressedForeground',
  },
  'header': {
    'background',
    'foreground',
    'border',
    'borderWidth',
    'titleSize',
    'paddingHorizontal',
    'paddingVertical',
  },
  'statusBar': {
    'background',
    'foreground',
    'border',
    'borderWidth',
    'fontSize',
  },
  'inputs': {
    'cursorColor',
    'selectionColor',
    'errorBorder',
    'hoverBackground',
    'radius',
    'background',
    'border',
    'borderWidth',
    'focusedBorder',
    'labelColor',
    'hintColor',
    'labelSize',
    'paddingHorizontal',
    'paddingVertical',
  },
  'cards': {'radius', 'background', 'border', 'borderWidth', 'elevation'},
  'menus': {
    'radius',
    'background',
    'foreground',
    'border',
    'borderWidth',
    'elevation',
    'fontSize',
    'paddingHorizontal',
    'paddingVertical',
  },
  'dialogs': {
    'radius',
    'background',
    'foreground',
    'border',
    'borderWidth',
    'elevation',
    'titleSize',
    'bodySize',
  },
  'chips': {
    'radius',
    'background',
    'foreground',
    'border',
    'borderWidth',
    'elevation',
    'selectedBackground',
    'fontSize',
    'paddingHorizontal',
    'paddingVertical',
  },
  'switches': {
    'activeTrack',
    'activeThumb',
    'inactiveTrack',
    'inactiveThumb',
    'border',
  },
  'tooltips': {
    'radius',
    'background',
    'foreground',
    'fontSize',
    'paddingHorizontal',
    'paddingVertical',
  },
  'scrollbars': {'radius', 'thickness', 'thumbColor', 'trackColor', 'border'},
  'pluginList': {
    'background',
    'foreground',
    'border',
    'activeBorder',
    'borderWidth',
    'radius',
    'paddingHorizontal',
    'paddingVertical',
    'spacing',
  },
  'accountProfile': {
    'background',
    'foreground',
    'border',
    'borderWidth',
    'radius',
    'paddingHorizontal',
    'paddingVertical',
    'signOutColor',
    'administratorColor',
  },
  'conversation': {
    'background',
    'incomingBackground',
    'incomingForeground',
    'outgoingBackground',
    'outgoingForeground',
    'quoteBackground',
    'quoteForeground',
    'quoteAccent',
    'radius',
  },
  'announcementDialog': {
    'background',
    'foreground',
    'border',
    'borderWidth',
    'radius',
    'elevation',
    'paddingHorizontal',
    'paddingVertical',
    'titleSize',
    'bodySize',
  },
  'announcementToast': {
    'background',
    'foreground',
    'fontSize',
    'paddingHorizontal',
    'paddingVertical',
  },
};

const themeControlRanges = <String, (double, double)>{
  'radius': (0, 32),
  'borderWidth': (0, 4),
  'elevation': (0, 8),
  'fontSize': (10, 24),
  'labelSize': (10, 24),
  'titleSize': (14, 32),
  'bodySize': (10, 24),
  'height': (44, 64),
  'paddingHorizontal': (0, 32),
  'paddingVertical': (0, 24),
  'thickness': (2, 12),
  'spacing': (0, 24),
};

/// Only supplied appearance overrides are stored; validation has one owner.
final class ControlStyle {
  const ControlStyle([this._values = const {}]);
  final Map<String, Object> _values;

  Color? color(String field) => _values[field] as Color?;
  double? number(String field) => _values[field] as double?;
  bool get isEmpty => _values.isEmpty;

  ControlStyle merge(ControlStyle other) => other.isEmpty
      ? this
      : ControlStyle(Map.unmodifiable({..._values, ...other._values}));
}

final class ControlAppearance {
  const ControlAppearance([this._styles = const {}]);
  final Map<String, ControlStyle> _styles;
  bool get isEmpty => _styles.isEmpty;
  ControlStyle operator [](String group) =>
      _styles[group] ?? const ControlStyle();

  ControlStyle effective(String group) => switch (group) {
    'filledButtons' ||
    'outlinedButtons' ||
    'textButtons' => this['buttons'].merge(this[group]),
    _ => this[group],
  };

  static ControlStyle _readStyle(ThemeReader reader) {
    final values = <String, Object>{};
    for (final field in reader.values.keys) {
      if (field == 'use') continue;
      final range = themeControlRanges[field];
      final value = range == null
          ? reader.color(field)
          : reader.number(field, range.$1, range.$2);
      if (value != null) values[field] = value;
    }
    return ControlStyle(Map.unmodifiable(values));
  }

  static Map<String, ControlStyle> readStyles(Object? value) {
    if (emptyThemeValue(value)) return const {};
    if (value is! Map<String, dynamic> || value.length > 32) {
      throw const FormatException('theme_styles');
    }
    final allowed = themeControlFields.values
        .expand((fields) => fields)
        .toSet();
    final names = RegExp(r'^[A-Za-z][A-Za-z0-9_-]{0,47}$');
    final styles = <String, ControlStyle>{};
    for (final entry in value.entries) {
      if (!names.hasMatch(entry.key)) {
        throw const FormatException('theme_style_name');
      }
      styles[entry.key] = _readStyle(ThemeReader(entry.value, allowed));
    }
    return styles;
  }

  factory ControlAppearance.read(
    Object? value,
    Map<String, ControlStyle> presets,
  ) {
    final groups = ThemeReader(value, themeControlFields.keys.toSet());
    final styles = <String, ControlStyle>{};
    for (final group in groups.values.entries) {
      final allowed = themeControlFields[group.key]!;
      final reader = ThemeReader(group.value, {...allowed, 'use'});
      final use = reader.values['use'];
      var base = const ControlStyle();
      if (!emptyThemeValue(use)) {
        final names = use is List ? use : [use];
        if (names.length > 8) throw const FormatException('theme_style_limit');
        for (final name in names) {
          final preset = presets[name];
          if (preset == null || !allowed.containsAll(preset._values.keys)) {
            throw const FormatException('theme_style_reference');
          }
          base = base.merge(preset);
        }
      }
      final style = base.merge(_readStyle(reader));
      if (!style.isEmpty) styles[group.key] = style;
    }
    return ControlAppearance(Map.unmodifiable(styles));
  }

  ControlAppearance merge(ControlAppearance other) => other.isEmpty
      ? this
      : ControlAppearance(
          Map.unmodifiable({
            for (final group in {..._styles.keys, ...other._styles.keys})
              group: this[group].merge(other[group]),
          }),
        );
}
