import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

import 'theme_reader.dart';

/// Layout decisions are based on the view, independent of the host OS.
const wideViewWidth = 760.0;

final class ThemeSpacing {
  const ThemeSpacing({
    this.pageInset,
    this.sectionInset = 20,
    this.sectionGap = 16,
    this.rowHeight = 48,
  });

  final double? pageInset;
  final double sectionInset;
  final double sectionGap;
  final double rowHeight;

  /// Shrink only horizontal whitespace when nested cards would squeeze the
  /// controls. Reserve up to six touch targets and keep the requested ratio.
  ({EdgeInsets page, EdgeInsets section}) insets(double width) {
    final page = pageInset ?? (width < wideViewWidth ? 16.0 : 24.0);
    final requested = (page + sectionInset) * 2;
    final content = math.min(width * .75, 6 * kMinInteractiveDimension);
    final available = width - content;
    final ratio = requested <= available ? 1.0 : available / requested;
    EdgeInsets fit(double inset) =>
        EdgeInsets.symmetric(horizontal: inset * ratio, vertical: inset);
    return (page: fit(page), section: fit(sectionInset));
  }

  factory ThemeSpacing.read(Object? value) {
    final r = ThemeReader(value, const {
      'pageInset',
      'sectionInset',
      'sectionGap',
      'rowHeight',
    });
    const defaults = ThemeSpacing();
    return ThemeSpacing(
      pageInset: r.number('pageInset', 0, 48),
      sectionInset: r.number('sectionInset', 0, 36) ?? defaults.sectionInset,
      sectionGap: r.number('sectionGap', 0, 32) ?? defaults.sectionGap,
      rowHeight: r.number('rowHeight', 48, 80) ?? defaults.rowHeight,
    );
  }
}

final class ThemeBackdrop {
  static const maxStops = 8;

  const ThemeBackdrop({
    this.gradient,
    this.angle = 90,
    this.imageOpacity = 0.16,
    this.imageFit = BoxFit.cover,
    this.alignment = Alignment.center,
  });

  final LinearGradient? gradient;
  final double angle;
  final double imageOpacity;
  final BoxFit imageFit;
  final Alignment alignment;

  factory ThemeBackdrop.read(Object? value) {
    final r = ThemeReader(value, const {
      'gradient',
      'angle',
      'imageOpacity',
      'imageFit',
      'alignX',
      'alignY',
    });
    final stops = r.values['gradient'];
    final degrees = r.number('angle', -360, 360) ?? 90;
    final angle = degrees * math.pi / 180;
    LinearGradient? gradient;
    if (!emptyThemeValue(stops) && stops != false) {
      if (stops is! List || stops.length < 2 || stops.length > maxStops) {
        throw const FormatException('theme_gradient');
      }
      final direction = Alignment(math.cos(angle), math.sin(angle));
      gradient = LinearGradient(
        begin: -direction,
        end: direction,
        colors: List.unmodifiable(stops.map(themeColor)),
      );
    }
    return ThemeBackdrop(
      gradient: gradient,
      angle: degrees,
      imageOpacity:
          r.number('imageOpacity', 0, 1) ?? const ThemeBackdrop().imageOpacity,
      imageFit: switch (r.text('imageFit', 10)) {
        null || 'cover' => BoxFit.cover,
        'contain' => BoxFit.contain,
        'fitWidth' => BoxFit.fitWidth,
        'fitHeight' => BoxFit.fitHeight,
        _ => throw const FormatException('theme_image_fit'),
      },
      alignment: Alignment(
        r.number('alignX', -1, 1) ?? 0,
        r.number('alignY', -1, 1) ?? 0,
      ),
    );
  }
}

/// Each role scales its native text sizes before system accessibility scaling.
final class ThemeType {
  const ThemeType._(
    this.family,
    this.scale,
    this.weight,
    this.height,
    this.spacing,
  );
  final String? family;
  final double scale;
  final FontWeight? weight;
  final double? height;
  final double? spacing;

  factory ThemeType.read(Object? value) {
    final r = ThemeReader(value, const {
      'fontFamily',
      'scale',
      'weight',
      'height',
      'letterSpacing',
    });
    final weight = r.integer('weight', 100, 900);
    if (weight != null && weight % 100 != 0) {
      throw const FormatException('theme_font_weight');
    }
    return ThemeType._(
      r.text('fontFamily', 80),
      r.number('scale', 0.8, 1.6) ?? 1,
      weight == null ? null : FontWeight.values[weight ~/ 100 - 1],
      r.number('height', 1, 2),
      r.number('letterSpacing', -1, 4),
    );
  }

  TextStyle? apply(TextStyle? style) => style?.copyWith(
    fontFamily: family,
    fontSize: style.fontSize == null ? null : style.fontSize! * scale,
    fontWeight: weight,
    height: height,
    letterSpacing: spacing,
  );
}

final class ThemeTypography {
  const ThemeTypography([this._roles = const {}]);
  final Map<String, ThemeType> _roles;

  factory ThemeTypography.read(Object? value) {
    final r = ThemeReader(value, const {
      'display',
      'headline',
      'title',
      'body',
      'label',
    });
    return ThemeTypography(
      Map.unmodifiable({
        for (final entry in r.values.entries)
          entry.key: ThemeType.read(entry.value),
      }),
    );
  }

  double scale(String role) => _roles[role]?.scale ?? 1;
  FontWeight? get titleWeight => _roles['title']?.weight;

  // Material chooses the script when Theme.of is read. Its platform styles
  // know the font family, but do not have a size until geometry is merged.
  Typography geometry(Typography base, double fontScale) {
    if (fontScale == 1 && _roles.values.every((role) => role.scale == 1)) {
      return base;
    }
    TextTheme scaled(TextTheme text) =>
        apply(fontScale == 1 ? text : text.apply(fontSizeFactor: fontScale));
    return base.copyWith(
      englishLike: scaled(base.englishLike),
      dense: scaled(base.dense),
      tall: scaled(base.tall),
    );
  }

  TextTheme apply(TextTheme text) {
    if (_roles.isEmpty) return text;
    final display = _roles['display'];
    final headline = _roles['headline'];
    final title = _roles['title'];
    final body = _roles['body'];
    final label = _roles['label'];
    return text.copyWith(
      displaySmall: display?.apply(text.displaySmall),
      displayMedium: display?.apply(text.displayMedium),
      displayLarge: display?.apply(text.displayLarge),
      headlineSmall: headline?.apply(text.headlineSmall),
      headlineMedium: headline?.apply(text.headlineMedium),
      headlineLarge: headline?.apply(text.headlineLarge),
      titleSmall: title?.apply(text.titleSmall),
      titleMedium: title?.apply(text.titleMedium),
      titleLarge: title?.apply(text.titleLarge),
      bodySmall: body?.apply(text.bodySmall),
      bodyMedium: body?.apply(text.bodyMedium),
      bodyLarge: body?.apply(text.bodyLarge),
      labelSmall: label?.apply(text.labelSmall),
      labelMedium: label?.apply(text.labelMedium),
      labelLarge: label?.apply(text.labelLarge),
    );
  }
}
