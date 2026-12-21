import 'package:material_ui/material_ui.dart';

import '../navigation/navigation_badge.dart';
import 'theme_reader.dart';

class NavigationAppearance {
  static const minSidebarWidth = 56.0;
  static const maxSidebarWidth = 320.0;
  static const sidebarTitleWidth = 144.0;

  const NavigationAppearance({
    this.radius = 10,
    this.iconSize = 21,
    this.itemWidth = 64,
    this.sidebarWidth = 208,
    this.compactSidebarWidth = minSidebarWidth,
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
    final reader = ThemeReader(value, const {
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
          reader.number('compactSidebarWidth', minSidebarWidth, 104) ??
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
    final r = ThemeReader(value, const {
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
    final reader = ThemeReader(value, const {
      'durationMs',
      'opacity',
      'offsetX',
      'offsetY',
      'scale',
      'curve',
    });
    final points = reader.values['curve'];
    var curve = Curves.easeOut;
    if (!emptyThemeValue(points)) {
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
}
