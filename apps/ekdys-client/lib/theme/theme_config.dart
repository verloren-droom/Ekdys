import 'dart:convert';

import 'package:material_ui/material_ui.dart';

import '../bounded_json.dart';
import 'theme_details.dart';
import 'theme_foundations.dart';
import 'theme_reader.dart';
import 'theme_styles.dart';
import 'theme_tokens.dart';

export 'theme_details.dart';
export 'theme_foundations.dart';
export 'theme_styles.dart';

part 'theme_draft.dart';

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

const maxThemeNameCharacters = 60;
const maxThemeBytes = 16 * 1024;
const maxThemeDepth = 8;

Map<String, dynamic> decodeThemeObject(
  String source, {
  int maxBytes = maxThemeBytes,
}) {
  return decodeBoundedObject(
    source,
    maxBytes: maxBytes,
    maxDepth: maxThemeDepth,
  );
}

const _visual = {
  'tokens',
  'seedColor',
  'pageMotion',
  'fontFamily',
  'fontScale',
  'controls',
  'badges',
  'typography',
  'layout',
  'backdrop',
};

const _properties = {..._visual, 'navigation'};
const _layerFields = {..._properties, 'light', 'dark'};

const _colors = {
  'highlight',
  'surface',
  'background',
  'navigation',
  'text',
  'mutedText',
  'border',
  'primary',
  'onPrimary',
  'primaryContainer',
  'onPrimaryContainer',
  'secondary',
  'onSecondary',
  'secondaryContainer',
  'onSecondaryContainer',
  'tertiary',
  'onTertiary',
  'tertiaryContainer',
  'onTertiaryContainer',
  'error',
  'onError',
  'errorContainer',
  'onErrorContainer',
  'surfaceContainer',
  'surfaceContainerHigh',
  'surfaceContainerHighest',
  'inverseSurface',
  'onInverseSurface',
  'shadow',
};

const _defaultIcons = {
  'plugins': 'widgets',
  'settings': 'settings',
  'account': 'person',
};

final themeImagePath = RegExp(r'^assets/[a-zA-Z0-9_-]{1,80}\.(png|jpg|jpeg)$');

/// The editable, platform-independent definition is the only persisted form.
/// No platform file handles or resolved Material themes live in the library.
final class ThemeDocument {
  const ThemeDocument._(this.name, this.images, this._source);
  static const standard = ThemeDocument._('Ekdys', {}, {'name': 'Ekdys'});

  final String name;
  final Map<String, String> images;
  final ThemeMap _source;
  ThemeMap toJson() => _source;

  ThemeDocument withImages(Map<String, String> next) =>
      ThemeDocument.read({..._source, 'images': next});

  factory ThemeDocument.read(ThemeMap source) =>
      ThemeDocument.index(source)..validateVariants();

  /// Already imported entries need only a name and asset references for the
  /// catalog. Validate every variant before allowing an entry to become active.
  factory ThemeDocument.index(ThemeMap source) {
    final r = ThemeReader(source, const {
      'name',
      'images',
      'builtInIcons',
      'styles',
      'compact',
      'highContrast',
      ..._layerFields,
    });
    final name =
        r.text('name', maxThemeNameCharacters) ??
        (throw const FormatException('theme_name_required'));
    final icons = ThemeReader(
      source['builtInIcons'],
      _defaultIcons.keys.toSet(),
    );
    for (final icon in icons.values.values) {
      if (!emptyThemeValue(icon) && !clientThemeIcons.containsKey(icon)) {
        throw const FormatException('theme_icon');
      }
    }
    final imageFields = ThemeReader(source['images'], const {
      'background',
      'plugins',
      'settings',
      'account',
    });
    final images = <String, String>{};
    for (final MapEntry(:key, :value) in imageFields.values.entries) {
      if (emptyThemeValue(value)) continue;
      if (value is! String || !themeImagePath.hasMatch(value)) {
        throw const FormatException('theme_image_path');
      }
      images[key] = value;
    }
    final document = ThemeDocument._(
      name,
      Map.unmodifiable(images),
      freezeTheme({...source, 'name': name}),
    );
    if (utf8.encode(jsonEncode(document)).length > maxThemeBytes) {
      throw const FormatException('theme_size');
    }
    return document;
  }

  void validateVariants() {
    if (identical(this, standard)) return;
    for (final compact in [false, if (_source.containsKey('compact')) true]) {
      for (final contrast in [
        false,
        if (_source.containsKey('highContrast')) true,
      ]) {
        resolve(Brightness.light, compact: compact, highContrast: contrast);
        if (_source.containsKey('light') ||
            _source.containsKey('dark') ||
            compact ||
            contrast) {
          resolve(Brightness.dark, compact: compact, highContrast: contrast);
        }
      }
    }
  }

  ThemeAppearance resolve(
    Brightness brightness, {
    bool compact = false,
    bool highContrast = false,
  }) {
    if (identical(this, standard)) return const ThemeAppearance();
    final layers = <ThemeMap>[];
    final palette = <String, Color>{};
    final colors = <ThemeMap>[];
    for (final layer in [
      _source,
      if (compact) ThemeReader(_source['compact'], _layerFields).values,
      if (highContrast)
        ThemeReader(_source['highContrast'], _layerFields).values,
    ]) {
      layers.add(layer);
      final variant = ThemeReader(layer[brightness.name], const {
        ..._visual,
        ..._colors,
      });
      if (variant.values.isNotEmpty) {
        colors.add(variant.values);
        layers.add({
          for (final key in variant.values.keys.where(_visual.contains))
            key: variant.values[key],
        });
      }
    }
    final tokens = ThemeTokens({
      for (final layer in layers) ...themeObject(layer['tokens']),
    });
    final styles = ControlAppearance.readStyles(
      tokens.substitute(_source['styles']),
    );
    for (final mode in colors) {
      for (final key in mode.keys.where(_colors.contains)) {
        final value = mode[key];
        if (!emptyThemeValue(value)) {
          palette[key] = themeColor(tokens.substitute(value));
        }
      }
    }
    var controls = const ControlAppearance();
    ThemeMap fields = {};
    for (final layer in layers) {
      fields = mergeTheme(fields, {
        for (final key in _properties)
          if (key != 'controls' && key != 'tokens' && layer.containsKey(key))
            key: key == 'fontFamily'
                ? layer[key]
                : tokens.substitute(layer[key]),
      });
      if (layer['controls'] != null) {
        controls = controls.merge(
          ControlAppearance.read(tokens.substitute(layer['controls']), styles),
        );
      }
    }
    final reader = ThemeReader(fields, _layerFields);
    final icons = themeObject(_source['builtInIcons']);
    return ThemeAppearance(
      variables: tokens.values,
      seedColor: reader.color('seedColor') ?? const ThemeAppearance().seedColor,
      palette: Map.unmodifiable(palette),
      navigation: NavigationAppearance.read(fields['navigation']),
      pageMotion: PageMotion.read(fields['pageMotion']),
      fontFamily: reader.text('fontFamily', 80),
      fontScale: reader.number('fontScale', 0.85, 1.4) ?? 1,
      typography: ThemeTypography.read(fields['typography']),
      layout: ThemeSpacing.read(fields['layout']),
      backdrop: ThemeBackdrop.read(fields['backdrop']),
      controls: controls,
      builtInIcons: Map.unmodifiable({
        ..._defaultIcons,
        for (final entry in icons.entries)
          if (!emptyThemeValue(entry.value)) entry.key: entry.value as String,
      }),
      images: images,
      badges: BadgeAppearance.read(fields['badges']),
    );
  }
}

/// One resolved appearance per visible view. Widgets only read final values.
final class ThemeAppearance {
  const ThemeAppearance({
    this.variables = const {},
    this.seedColor = const Color(0xff5266eb),
    this.palette = const {},
    this.navigation = const NavigationAppearance(),
    this.pageMotion = const PageMotion(),
    this.fontFamily,
    this.fontScale = 1,
    this.typography = const ThemeTypography(),
    this.layout = const ThemeSpacing(),
    this.backdrop = const ThemeBackdrop(),
    this.controls = const ControlAppearance(),
    this.images = const {},
    this.badges = const BadgeAppearance(),
    this.builtInIcons = _defaultIcons,
  });

  final Map<String, Object> variables;
  final Color seedColor;
  final Map<String, Color> palette;
  final NavigationAppearance navigation;
  final PageMotion pageMotion;
  final String? fontFamily;
  final double fontScale;
  final ThemeTypography typography;
  final ThemeSpacing layout;
  final ThemeBackdrop backdrop;
  final ControlAppearance controls;
  final Map<String, String> images;
  final BadgeAppearance badges;
  final Map<String, String> builtInIcons;

  bool get showsBackground =>
      images.containsKey('background') && backdrop.imageOpacity > 0;

  Color conversationBackground(ColorScheme colors) =>
      controls['conversation'].color('background') ??
      (showsBackground || backdrop.gradient != null
          ? Colors.transparent
          : colors.surface);

  IconData? icon(String id) => clientThemeIcons[builtInIcons[id]];
  Color highlight(ThemeData theme) =>
      palette['highlight'] ?? theme.colorScheme.primary;
}
