import 'package:material_ui/material_ui.dart';

import '../platform/system_fonts.dart';
import 'theme_config.dart';
import 'theme_controls.dart';

export 'theme_controls.dart'
    show contrastingInk, contrastForeground, messageColors;

MenuStyle attachmentMenuStyle(ColorScheme colors) => MenuStyle(
  minimumSize: const WidgetStatePropertyAll(Size(172, 0)),
  padding: const WidgetStatePropertyAll(
    EdgeInsets.symmetric(horizontal: 6, vertical: 4),
  ),
  shape: WidgetStatePropertyAll(
    RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
  ),
  side: WidgetStatePropertyAll(
    BorderSide(color: colors.onSurface.withValues(alpha: 0.14), width: 0.5),
  ),
  shadowColor: WidgetStatePropertyAll(colors.shadow.withValues(alpha: 0.18)),
  elevation: const WidgetStatePropertyAll(3),
);

class ClientAppearance extends ThemeExtension<ClientAppearance> {
  const ClientAppearance(this.config);
  final ThemeAppearance config;

  static ThemeAppearance of(BuildContext context) =>
      Theme.of(context).extension<ClientAppearance>()?.config ??
      const ThemeAppearance();

  @override
  ClientAppearance copyWith({ThemeAppearance? config}) =>
      ClientAppearance(config ?? this.config);

  @override
  ClientAppearance lerp(ClientAppearance? other, double t) =>
      other == null || t < 0.5 ? this : other;
}

ColorScheme _colorScheme(
  ThemeAppearance appearance,
  Brightness brightness,
  bool highContrast,
) {
  final dark = brightness == Brightness.dark;
  final p = appearance.palette;
  final seed = ColorScheme.fromSeed(
    seedColor: appearance.seedColor,
    brightness: brightness,
    contrastLevel: highContrast ? 1 : 0,
  );
  Color? ink(String background, String foreground) =>
      p[foreground] ??
      (p[background] == null ? null : contrastingInk(p[background]!));
  return seed.copyWith(
    primary: p['primary'],
    onPrimary: ink('primary', 'onPrimary'),
    primaryContainer: p['primaryContainer'],
    onPrimaryContainer: ink('primaryContainer', 'onPrimaryContainer'),
    secondary: p['secondary'],
    onSecondary: ink('secondary', 'onSecondary'),
    secondaryContainer: p['secondaryContainer'],
    onSecondaryContainer: ink('secondaryContainer', 'onSecondaryContainer'),
    tertiary: p['tertiary'],
    onTertiary: ink('tertiary', 'onTertiary'),
    tertiaryContainer: p['tertiaryContainer'],
    onTertiaryContainer: ink('tertiaryContainer', 'onTertiaryContainer'),
    error: p['error'],
    onError: ink('error', 'onError'),
    errorContainer: p['errorContainer'],
    onErrorContainer: ink('errorContainer', 'onErrorContainer'),
    surface:
        p['surface'] ??
        (dark ? const Color(0xff191b21) : const Color(0xffffffff)),
    surfaceContainerLow:
        p['navigation'] ??
        (dark ? const Color(0xff15171c) : const Color(0xfff9fafb)),
    surfaceContainer: p['surfaceContainer'],
    surfaceContainerHigh: p['surfaceContainerHigh'],
    surfaceContainerHighest: p['surfaceContainerHighest'],
    onSurface: ink('surface', 'text'),
    onSurfaceVariant: p['mutedText'],
    inverseSurface: p['inverseSurface'],
    onInverseSurface: ink('inverseSurface', 'onInverseSurface'),
    outline: p['border'],
    outlineVariant:
        p['border'] ??
        (highContrast
            ? seed.outline
            : dark
            ? const Color(0xff2b2e36)
            : const Color(0xffe8eaf0)),
    shadow: p['shadow'],
  );
}

/// A color swatch needs the scheme alone. Material controls and text styles
/// are built only for a visible app or an open preview.
final class ThemeRenderer {
  ThemeRenderer(this.appearance, this.brightness, {this.highContrast = false});

  final ThemeAppearance appearance;
  final Brightness brightness;
  final bool highContrast;
  late final ColorScheme colorScheme = _colorScheme(
    appearance,
    brightness,
    highContrast,
  );
  late final ThemeData base = _render();

  // Buttons, chips and dialogs replace whole text styles. Build their overrides
  // from the same script geometry that Material uses for the surrounding view.
  ScriptCategory? _script;
  late ThemeData _styled;

  ThemeData forScript(ScriptCategory script) {
    if (_script != script) {
      _styled = applyControlThemes(base, appearance.controls, script);
      _script = script;
    }
    return _styled;
  }

  Color get scaffoldBackgroundColor =>
      appearance.palette['background'] ??
      (brightness == Brightness.dark
          ? const Color(0xff111318)
          : const Color(0xfff5f6f9));

  ThemeData _render() {
    final colors = colorScheme;
    final base = ThemeData(
      useMaterial3: true,
      brightness: brightness,
      colorScheme: colors,
      fontFamily: appearance.fontFamily,
      fontFamilyFallback: systemFontFallback,
    );
    final type = appearance.typography;
    return base.copyWith(
      extensions: [ClientAppearance(appearance)],
      typography: type.geometry(base.typography, appearance.fontScale),
      textTheme: type.apply(base.textTheme),
      primaryTextTheme: type.apply(base.primaryTextTheme),
      scaffoldBackgroundColor: scaffoldBackgroundColor,
      dividerColor: colors.outlineVariant,
    );
  }
}
