enum BadgeCountFormat { exact, compact }

enum BadgeGlyph { dot, refresh, restart, download, bell, warning }

enum NavigationBadgeType { mismatch, count, update }

/// A presentation hint, never the authority for unread data or update state.
class NavigationBadge {
  const NavigationBadge({
    this.count,
    this.attention = false,
    this.glyph,
    this.packageMismatch = false,
    this.updateAvailable = false,
    this.order = NavigationBadgeType.values,
  });
  final int? count;
  final bool attention;
  final BadgeGlyph? glyph;
  final bool packageMismatch;
  final bool updateAvailable;
  final List<NavigationBadgeType> order;
  bool get hasStatus => packageMismatch || updateAvailable;
  bool get visible => count != 0 || attention || hasStatus;

  NavigationBadgeType? primary({bool showCount = true}) {
    for (final type in order) {
      final available = switch (type) {
        NavigationBadgeType.mismatch => packageMismatch,
        NavigationBadgeType.count => showCount && (count ?? 0) > 0,
        NavigationBadgeType.update => updateAvailable,
      };
      if (available) return type;
    }
    return null;
  }

  String? countLabel({
    BadgeCountFormat format = BadgeCountFormat.exact,
    int? maxCount,
  }) {
    final number = count;
    if (number == null || number == 0) return null;
    final limit =
        maxCount ?? (format == BadgeCountFormat.exact ? 999 : _maxCount);
    final displayed = number > limit ? limit : number;
    final text = format == BadgeCountFormat.exact
        ? '$displayed'
        : _compact(displayed);
    return number > limit ? '$text+' : text;
  }

  static const _maxCount = 999999999;

  static String _compact(int count) {
    if (count < 1000) return '$count';
    final (unit, suffix) = switch (count) {
      >= 1000000 => (1000000, 'm'),
      >= 10000 => (10000, 'w'),
      _ => (1000, 'k'),
    };
    final whole = count ~/ unit;
    final decimal = (count % unit) * 10 ~/ unit;
    return decimal == 0 ? '$whole$suffix' : '$whole.$decimal$suffix';
  }

  static NavigationBadge? combine(
    Iterable<NavigationBadge?> badges, {
    List<NavigationBadgeType>? order,
  }) {
    var count = 0;
    var attention = false;
    var packageMismatch = false;
    var updateAvailable = false;
    var visibleCount = 0;
    BadgeGlyph? glyph;
    List<NavigationBadgeType>? singleOrder;
    for (final badge in badges) {
      if (badge == null || !badge.visible) continue;
      glyph = ++visibleCount == 1 ? badge.glyph : null;
      singleOrder = visibleCount == 1 ? badge.order : null;
      count = (count + (badge.count ?? 0)).clamp(0, _maxCount);
      attention |= badge.attention || (badge.count == null && !badge.hasStatus);
      packageMismatch |= badge.packageMismatch;
      updateAvailable |= badge.updateAvailable;
    }
    return visibleCount == 0
        ? null
        : NavigationBadge(
            count: count == 0 ? null : count,
            attention: attention,
            glyph: glyph,
            packageMismatch: packageMismatch,
            updateAvailable: updateAvailable,
            order: order ?? singleOrder ?? NavigationBadgeType.values,
          );
  }
}
