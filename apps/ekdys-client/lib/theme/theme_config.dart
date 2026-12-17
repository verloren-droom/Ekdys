import '../bounded_json.dart';

import 'package:material_ui/material_ui.dart';

import '../display_text.dart';
import '../navigation/navigation_badge.dart';
import 'theme_tokens.dart';

/// Themes contain appearance and safe UI bindings. Icons are compiled glyphs.
const clientThemeIcons = <String, IconData>{
  'widgets': Icons.widgets_outlined,
  'tune': Icons.tune_rounded,
  'person': Icons.person_outline_rounded,
  'settings': Icons.settings_outlined,
  'extension': Icons.extension_outlined,
  'folder': Icons.folder_outlined,
  'grid': Icons.grid_view_rounded,
  'cloud': Icons.cloud_outlined,
  'chat': Icons.chat_bubble_outline_rounded,
  'star': Icons.star_outline_rounded,
  'home': Icons.home_outlined,
  'palette': Icons.palette_outlined,
};

const maxThemeBytes = 16384;

const _controlFields = <String, Set<String>>{
  'buttons': {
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
    'pressedBackground',
    'disabledBackground',
    'disabledForeground',
  },
  'inputs': {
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

const _controlRanges = <String, (double, double)>{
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
class ControlStyle {
  const ControlStyle([this._values = const {}]);
  final Map<String, Object> _values;

  Color? color(String field) => _values[field] as Color?;
  double? number(String field) => _values[field] as double?;
  bool get isEmpty => _values.isEmpty;

  ControlStyle merge(ControlStyle other) => other.isEmpty
      ? this
      : ControlStyle(Map.unmodifiable({..._values, ...other._values}));

  Map<String, Object> toJson() => {
    for (final entry in _values.entries)
      entry.key: entry.value is Color
          ? _hex(entry.value as Color)
          : entry.value,
  };
}

class ControlAppearance {
  const ControlAppearance([this._styles = const {}]);
  final Map<String, ControlStyle> _styles;
  bool get isEmpty => _styles.isEmpty;
  ControlStyle operator [](String group) =>
      _styles[group] ?? const ControlStyle();

  static ControlStyle _readStyle(_ThemeReader reader) {
    final values = <String, Object>{};
    for (final field in reader.values.keys) {
      if (field == 'use') continue;
      final range = _controlRanges[field];
      final value = range == null
          ? reader.color(field)
          : reader.number(field, range.$1, range.$2);
      if (value != null) values[field] = value;
    }
    return ControlStyle(Map.unmodifiable(values));
  }

  static Map<String, ControlStyle> readStyles(Object? value) {
    if (_emptyValue(value)) return const {};
    if (value is! Map<String, dynamic> || value.length > 32) {
      throw const FormatException('theme_styles');
    }
    final allowed = _controlFields.values.expand((fields) => fields).toSet();
    final names = RegExp(r'^[A-Za-z][A-Za-z0-9_-]{0,47}$');
    final styles = <String, ControlStyle>{};
    for (final entry in value.entries) {
      if (!names.hasMatch(entry.key)) {
        throw const FormatException('theme_style_name');
      }
      styles[entry.key] = _readStyle(_ThemeReader(entry.value, allowed));
    }
    return styles;
  }

  factory ControlAppearance.read(
    Object? value,
    Map<String, ControlStyle> presets,
  ) {
    final groups = _ThemeReader(value, _controlFields.keys.toSet());
    final styles = <String, ControlStyle>{};
    for (final group in groups.values.entries) {
      final allowed = _controlFields[group.key]!;
      final reader = _ThemeReader(group.value, {...allowed, 'use'});
      final use = reader.values['use'];
      var base = const ControlStyle();
      if (!_emptyValue(use)) {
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

  Map<String, Object> toJson() => {
    for (final entry in _styles.entries) entry.key: entry.value.toJson(),
  };
}

Map<String, dynamic> decodeThemeObject(
  String source, {
  int maxBytes = maxThemeBytes,
}) {
  return decodeBoundedObject(source, maxBytes: maxBytes);
}

class ClientPalette {
  const ClientPalette({
    this.highlight,
    this.surface,
    this.background,
    this.navigation,
    this.text,
    this.mutedText,
    this.border,
    this.controls = const ControlAppearance(),
  });

  final Color? highlight;
  final Color? surface;
  final Color? background;
  final Color? navigation;
  final Color? text;
  final Color? mutedText;
  final Color? border;
  final ControlAppearance controls;

  factory ClientPalette.read(Object? value, Map<String, ControlStyle> presets) {
    final reader = _ThemeReader(value, const {
      'highlight',
      'surface',
      'background',
      'navigation',
      'text',
      'mutedText',
      'border',
      'controls',
    });
    return ClientPalette(
      highlight: reader.color('highlight'),
      surface: reader.color('surface'),
      background: reader.color('background'),
      navigation: reader.color('navigation'),
      text: reader.color('text'),
      mutedText: reader.color('mutedText'),
      border: reader.color('border'),
      controls: ControlAppearance.read(reader.values['controls'], presets),
    );
  }

  Map<String, Object> toJson() => {
    if (!controls.isEmpty) 'controls': controls.toJson(),
    for (final entry in {
      'highlight': highlight,
      'surface': surface,
      'background': background,
      'navigation': navigation,
      'text': text,
      'mutedText': mutedText,
      'border': border,
    }.entries)
      if (entry.value != null) entry.key: _hex(entry.value!),
  };
}

class NavigationAppearance {
  static const sidebarIconWidth = 72.0;
  static const maxSidebarWidth = 320.0;
  static const sidebarTitleWidth = 144.0;

  const NavigationAppearance({
    this.radius = 10,
    this.iconSize = 21,
    this.itemWidth = 64,
    this.sidebarWidth = 208,
    this.compactSidebarWidth = sidebarIconWidth,
    this.labelSize = 14,
    this.bottomLabelSize = 11,
    this.animationMs = 160,
    this.edgeHighlight,
    this.edgeHighlightWidth = 2,
  });

  final double radius;
  final double iconSize;
  final double itemWidth;
  final double sidebarWidth;
  final double compactSidebarWidth;
  final double labelSize;
  final double bottomLabelSize;
  final int animationMs;
  final Color? edgeHighlight;
  final double edgeHighlightWidth;

  factory NavigationAppearance.read(Object? value) {
    final reader = _ThemeReader(value, const {
      'radius',
      'iconSize',
      'itemWidth',
      'sidebarWidth',
      'compactSidebarWidth',
      'labelSize',
      'bottomLabelSize',
      'animationMs',
      'edgeHighlight',
      'edgeHighlightWidth',
    });
    const defaults = NavigationAppearance();
    return NavigationAppearance(
      radius: reader.number('radius', 0, 24) ?? defaults.radius,
      iconSize: reader.number('iconSize', 16, 28) ?? defaults.iconSize,
      itemWidth: reader.number('itemWidth', 64, 104) ?? defaults.itemWidth,
      sidebarWidth:
          reader.number('sidebarWidth', 168, maxSidebarWidth) ??
          defaults.sidebarWidth,
      compactSidebarWidth:
          reader.number('compactSidebarWidth', sidebarIconWidth, 104) ??
          defaults.compactSidebarWidth,
      labelSize: reader.number('labelSize', 12, 20) ?? defaults.labelSize,
      bottomLabelSize:
          reader.number('bottomLabelSize', 11, 16) ?? defaults.bottomLabelSize,
      animationMs:
          reader.integer('animationMs', 0, 300) ?? defaults.animationMs,
      edgeHighlight: reader.color('edgeHighlight'),
      edgeHighlightWidth:
          reader.number('edgeHighlightWidth', 1, 4) ??
          defaults.edgeHighlightWidth,
    );
  }

  Map<String, Object> toJson() => {
    'radius': radius,
    'iconSize': iconSize,
    'itemWidth': itemWidth,
    'sidebarWidth': sidebarWidth,
    'compactSidebarWidth': compactSidebarWidth,
    'labelSize': labelSize,
    'bottomLabelSize': bottomLabelSize,
    'animationMs': animationMs,
    if (edgeHighlight case final color?) 'edgeHighlight': _hex(color),
    'edgeHighlightWidth': edgeHighlightWidth,
  };
}

class BadgeAppearance {
  const BadgeAppearance({
    this.visible = true,
    this.showCount = true,
    this.countFormat = BadgeCountFormat.exact,
    this.maxCount,
    this.background,
    this.foreground,
    this.size = 16,
    this.maxWidth = 40,
    this.dotSize = 7,
    this.icon,
    this.iconSize = 10,
    this.fontSize = 10,
    this.offsetX = 6,
    this.offsetY = -4,
  });
  final bool visible;
  final bool showCount;
  final BadgeCountFormat countFormat;
  final int? maxCount;
  final Color? background;
  final Color? foreground;
  final double size;
  final double maxWidth;
  final double dotSize;
  final BadgeGlyph? icon;
  final double iconSize;
  final double fontSize;
  final double offsetX;
  final double offsetY;

  factory BadgeAppearance.read(Object? value) {
    final r = _ThemeReader(value, const {
      'visible',
      'showCount',
      'countFormat',
      'maxCount',
      'background',
      'foreground',
      'size',
      'maxWidth',
      'dotSize',
      'icon',
      'iconSize',
      'fontSize',
      'offsetX',
      'offsetY',
    });
    const defaults = BadgeAppearance();
    final icon = r.text('icon', 8);
    return BadgeAppearance(
      visible: r.boolean('visible') ?? defaults.visible,
      showCount: r.boolean('showCount') ?? defaults.showCount,
      countFormat: switch (r.text('countFormat', 7)) {
        null || 'exact' => BadgeCountFormat.exact,
        'compact' => BadgeCountFormat.compact,
        _ => throw const FormatException('theme_badge_count_format'),
      },
      maxCount: r.integer('maxCount', 9, 99999),
      background: r.color('background'),
      foreground: r.color('foreground'),
      size: r.number('size', 12, 24) ?? defaults.size,
      maxWidth: r.number('maxWidth', 24, 56) ?? defaults.maxWidth,
      dotSize: r.number('dotSize', 4, 10) ?? defaults.dotSize,
      icon: icon == null
          ? null
          : BadgeGlyph.values.firstWhere(
              (glyph) => glyph.name == icon,
              orElse: () => throw const FormatException('theme_badge_icon'),
            ),
      iconSize: r.number('iconSize', 6, 16) ?? defaults.iconSize,
      fontSize: r.number('fontSize', 8, 14) ?? defaults.fontSize,
      offsetX: r.number('offsetX', -8, 10) ?? defaults.offsetX,
      offsetY: r.number('offsetY', -8, 8) ?? defaults.offsetY,
    );
  }

  Map<String, Object?> toJson() => {
    'visible': visible,
    'showCount': showCount,
    'countFormat': countFormat.name,
    if (maxCount != null) 'maxCount': maxCount,
    if (background != null) 'background': _hex(background!),
    if (foreground != null) 'foreground': _hex(foreground!),
    'size': size,
    'maxWidth': maxWidth,
    'dotSize': dotSize,
    if (icon != null) 'icon': icon!.name,
    'iconSize': iconSize,
    'fontSize': fontSize,
    'offsetX': offsetX,
    'offsetY': offsetY,
  };
}

class PageMotion {
  const PageMotion({
    this.durationMs = 160,
    this.opacity = 0,
    this.offset = Offset.zero,
    this.scale = 1,
    this.curve = Curves.easeOut,
  });

  final int durationMs;
  final double opacity;
  final Offset offset;
  final double scale;
  final Cubic curve;
  bool get animates =>
      durationMs > 0 && (opacity != 1 || offset != Offset.zero || scale != 1);

  factory PageMotion.read(Object? value) {
    final reader = _ThemeReader(value, const {
      'durationMs',
      'opacity',
      'offsetX',
      'offsetY',
      'scale',
      'curve',
    });
    final points = reader.values['curve'];
    var curve = Curves.easeOut;
    if (!_emptyValue(points)) {
      if (points is! List ||
          points.length != 4 ||
          points.any((p) => p is! num || !p.isFinite || p < 0 || p > 1)) {
        throw const FormatException('theme_motion_curve');
      }
      final p = points.cast<num>();
      curve = Cubic(
        p[0].toDouble(),
        p[1].toDouble(),
        p[2].toDouble(),
        p[3].toDouble(),
      );
    }
    const defaults = PageMotion();
    return PageMotion(
      durationMs: reader.integer('durationMs', 0, 300) ?? defaults.durationMs,
      opacity: reader.number('opacity', 0, 1) ?? defaults.opacity,
      offset: Offset(
        reader.number('offsetX', -48, 48) ?? 0,
        reader.number('offsetY', -48, 48) ?? 0,
      ),
      scale: reader.number('scale', 0.9, 1.1) ?? defaults.scale,
      curve: curve,
    );
  }

  Map<String, Object> toJson() => {
    'durationMs': durationMs,
    'opacity': opacity,
    'offsetX': offset.dx,
    'offsetY': offset.dy,
    'scale': scale,
    'curve': [curve.a, curve.b, curve.c, curve.d],
  };
}

class ClientThemeConfig {
  const ClientThemeConfig({
    this.name = 'Ekdys',
    this.seedColor = const Color(0xff5266eb),
    this.light = const ClientPalette(),
    this.dark = const ClientPalette(),
    this.navigation = const NavigationAppearance(),
    this.pageMotion = const PageMotion(),
    this.fontFamily,
    this.fontScale = 1,
    this.controls = const ControlAppearance(),
    this.images = const {},
    this.badges = const BadgeAppearance(),
    this.builtInIcons = const {
      'plugins': 'widgets',
      'settings': 'settings',
      'account': 'person',
    },
  });

  final String name;
  final Color seedColor;
  final ClientPalette light;
  final ClientPalette dark;
  final NavigationAppearance navigation;
  final PageMotion pageMotion;
  final String? fontFamily;
  final double fontScale;
  final ControlAppearance controls;
  final Map<String, String> images;
  final BadgeAppearance badges;
  final Map<String, String?> builtInIcons;

  ClientPalette palette(Brightness brightness) =>
      brightness == Brightness.dark ? dark : light;
  ControlAppearance controlsFor(Brightness brightness) =>
      controls.merge(palette(brightness).controls);
  IconData? icon(String id) => clientThemeIcons[builtInIcons[id]];
  Color highlight(ThemeData theme) =>
      palette(theme.brightness).highlight ?? theme.colorScheme.primary;

  factory ClientThemeConfig.read(Map<String, dynamic> source) {
    final value = resolveThemeTokens(source);
    final reader = _ThemeReader(value, const {
      'name',
      'seedColor',
      'light',
      'dark',
      'navigation',
      'pageMotion',
      'fontFamily',
      'fontScale',
      'controls',
      'styles',
      'builtInIcons',
      'images',
      'badges',
    });
    final presets = ControlAppearance.readStyles(value['styles']);
    const defaults = ClientThemeConfig();
    final icons = _ThemeReader(
      reader.values['builtInIcons'],
      defaults.builtInIcons.keys.toSet(),
    );
    final builtInIcons = {...defaults.builtInIcons};
    for (final entry in icons.values.entries) {
      if (_emptyValue(entry.value)) continue;
      if (!clientThemeIcons.containsKey(entry.value)) {
        throw const FormatException('theme_icon');
      }
      builtInIcons[entry.key] = entry.value as String?;
    }
    final imageFields = _ThemeReader(value['images'], const {
      'background',
      'plugins',
      'settings',
      'account',
    });
    final images = <String, String>{};
    for (final entry in imageFields.values.entries) {
      if (_emptyValue(entry.value)) continue;
      if (entry.value is! String ||
          !RegExp(r'^assets/[a-zA-Z0-9_-]{1,80}\.(png|jpg|jpeg)$')
              .hasMatch(entry.value as String)) {
        throw const FormatException('theme_image_path');
      }
      images[entry.key] = entry.value as String;
    }
    return ClientThemeConfig(
      name:
          reader.text('name', 60) ??
          (throw const FormatException('theme_name_required')),
      seedColor: reader.color('seedColor') ?? defaults.seedColor,
      light: ClientPalette.read(value['light'], presets),
      dark: ClientPalette.read(value['dark'], presets),
      navigation: NavigationAppearance.read(value['navigation']),
      pageMotion: PageMotion.read(value['pageMotion']),
      fontFamily: reader.text('fontFamily', 80),
      fontScale: reader.number('fontScale', 0.85, 1.4) ?? defaults.fontScale,
      controls: ControlAppearance.read(value['controls'], presets),
      builtInIcons: Map.unmodifiable(builtInIcons),
      images: Map.unmodifiable(images),
      badges: BadgeAppearance.read(value['badges']),
    );
  }

  Map<String, Object?> toJson() => {
    'name': name,
    'seedColor': _hex(seedColor),
    'light': light.toJson(),
    'dark': dark.toJson(),
    'navigation': navigation.toJson(),
    'pageMotion': pageMotion.toJson(),
    if (fontFamily != null) 'fontFamily': fontFamily,
    'fontScale': fontScale,
    if (!controls.isEmpty) 'controls': controls.toJson(),
    'builtInIcons': builtInIcons,
    if (images.isNotEmpty) 'images': images,
    'badges': badges.toJson(),
  };
}

String _hex(Color color) =>
    '#${(color.toARGB32() & 0xffffff).toRadixString(16).padLeft(6, '0')}';

class _ThemeReader {
  _ThemeReader(Object? value, Set<String> fields)
    : values = _emptyValue(value) || (value is Map && value.isEmpty)
          ? const <String, dynamic>{}
          : value is Map<String, dynamic>
          ? value
          : throw const FormatException('theme_object') {
    if (values.keys.any((key) => !fields.contains(key))) {
      throw const FormatException('theme_field');
    }
  }

  final Map<String, dynamic> values;

  bool? boolean(String key) {
    final value = values[key];
    if (_emptyValue(value)) return null;
    if (value is! bool) throw const FormatException('theme_boolean');
    return value;
  }

  Color? color(String key) {
    if (_emptyValue(values[key])) return null;
    final value = values[key];
    if (value is! String || !RegExp(r'^#[0-9a-fA-F]{6}$').hasMatch(value)) {
      throw const FormatException('theme_color');
    }
    return Color(0xff000000 | int.parse(value.substring(1), radix: 16));
  }

  double? number(String key, double min, double max) {
    if (_emptyValue(values[key])) return null;
    final value = values[key];
    if (value is! num || !value.isFinite || value < min || value > max) {
      throw const FormatException('theme_number');
    }
    return value.toDouble();
  }

  int? integer(String key, int min, int max) {
    final value = number(key, min.toDouble(), max.toDouble());
    if (value == null) return null;
    if (value != value.roundToDouble()) {
      throw const FormatException('theme_integer');
    }
    return value.toInt();
  }

  String? text(String key, int max) {
    if (_emptyValue(values[key])) return null;
    final value = values[key];
    if (value is! String) {
      throw const FormatException('theme_text');
    }
    return displayTitle(value, maxCharacters: max);
  }
}

bool _emptyValue(Object? value) =>
    value == null || (value is String && value.trim().isEmpty);
