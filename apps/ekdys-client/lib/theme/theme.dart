import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:material_ui/material_ui.dart';

import 'theme_config.dart';
import 'theme_controls.dart';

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
  final ClientThemeConfig config;

  static ClientThemeConfig of(BuildContext context) =>
      Theme.of(context).extension<ClientAppearance>()?.config ??
      const ClientThemeConfig();

  @override
  ClientAppearance copyWith({ClientThemeConfig? config}) =>
      ClientAppearance(config ?? this.config);

  @override
  ClientAppearance lerp(ClientAppearance? other, double t) =>
      other == null || t < 0.5 ? this : other;
}

ThemeData clientTheme(
  Brightness brightness, [
  ClientThemeConfig config = const ClientThemeConfig(),
]) {
  final dark = brightness == Brightness.dark;
  final palette = config.palette(brightness);
  final colors =
      ColorScheme.fromSeed(
        seedColor: config.seedColor,
        brightness: brightness,
      ).copyWith(
        surface:
            palette.surface ??
            (dark ? const Color(0xff191b21) : const Color(0xffffffff)),
        surfaceContainerLow:
            palette.navigation ??
            (dark ? const Color(0xff15171c) : const Color(0xfff9fafb)),
        onSurface: palette.text,
        onSurfaceVariant: palette.mutedText,
        outline: palette.border,
        outlineVariant:
            palette.border ??
            (dark ? const Color(0xff2b2e36) : const Color(0xffe8eaf0)),
      );
  final base = ThemeData(
    useMaterial3: true,
    brightness: brightness,
    colorScheme: colors,
    fontFamily: config.fontFamily,
    fontFamilyFallback: defaultTargetPlatform == TargetPlatform.windows
        ? const ['Microsoft YaHei UI', 'Microsoft YaHei']
        : null,
  );
  return applyControlThemes(
    base.copyWith(
      extensions: [ClientAppearance(config)],
      textTheme: base.textTheme.apply(fontSizeFactor: config.fontScale),
      scaffoldBackgroundColor:
          palette.background ??
          (dark ? const Color(0xff111318) : const Color(0xfff5f6f9)),
      dividerColor: colors.outlineVariant,
    ),
    config.controlsFor(brightness),
  );
}
