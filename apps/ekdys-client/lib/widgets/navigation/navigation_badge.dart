import 'package:material_ui/material_ui.dart';

import '../../navigation/navigation_badge.dart';
import '../../strings.dart';
import '../../theme/theme.dart';

String navigationBadgeDescription(
  NavigationBadge badge,
  ClientStrings strings,
) => [
  if (badge.count case final count? when count > 0)
    '$count ${strings.notifications}',
  if (badge.packageMismatch) strings.badgePackageMismatch,
  if (badge.updateAvailable) strings.badgeUpdateAvailable,
  if (badge.attention || (badge.count == null && !badge.hasStatus))
    strings.newAlerts,
].join(' · ');

/// Shared by icons, avatars and text-only overflow entries.
class NavigationBadgeLabel extends StatelessWidget {
  const NavigationBadgeLabel({
    super.key,
    required this.badge,
    this.semanticLabel,
  });
  final NavigationBadge badge;
  final String? semanticLabel;

  @override
  Widget build(BuildContext context) {
    final style = ClientAppearance.of(context).badges;
    if (!style.visible || !badge.visible) return const SizedBox.shrink();
    final colors = Theme.of(context).colorScheme;
    final primary = badge.primary(showCount: style.showCount);
    final label = primary == NavigationBadgeType.count
        ? badge.countLabel(format: style.countFormat, maxCount: style.maxCount)
        : null;
    final glyph = switch (primary) {
      NavigationBadgeType.mismatch => BadgeGlyph.warning,
      NavigationBadgeType.update => BadgeGlyph.refresh,
      _ => style.icon ?? badge.glyph ?? BadgeGlyph.dot,
    };
    Widget mark({String? text, BadgeGlyph? glyph}) {
      final icon = switch (glyph) {
        BadgeGlyph.dot || null => null,
        BadgeGlyph.refresh => Icons.refresh_rounded,
        BadgeGlyph.restart => Icons.restart_alt_rounded,
        BadgeGlyph.download => Icons.download_rounded,
        BadgeGlyph.bell => Icons.notifications_rounded,
        BadgeGlyph.warning => Icons.priority_high_rounded,
      };
      final height = text == null && icon == null ? style.dotSize : style.size;
      final warning = glyph == BadgeGlyph.warning;
      final foreground =
          style.foreground ?? (warning ? colors.onError : colors.onPrimary);
      return Container(
        height: height,
        constraints: BoxConstraints(minWidth: height, maxWidth: style.maxWidth),
        padding: text == null
            ? EdgeInsets.zero
            : const EdgeInsets.symmetric(horizontal: 4),
        decoration: BoxDecoration(
          color: style.background ?? (warning ? colors.error : colors.primary),
          borderRadius: BorderRadius.circular(height / 2),
        ),
        child: text != null
            ? FittedBox(
                fit: BoxFit.scaleDown,
                child: Text(
                  text,
                  maxLines: 1,
                  softWrap: false,
                  style: TextStyle(
                    color: foreground,
                    fontSize: style.fontSize,
                    height: 1.2,
                    letterSpacing: 0,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              )
            : SizedBox.square(
                dimension: height,
                child: icon == null
                    ? null
                    : Center(
                        child: Icon(
                          icon,
                          color: foreground,
                          size: style.iconSize.clamp(6, height - 4),
                        ),
                      ),
              ),
      );
    }

    final s = ClientStrings.resolve(Localizations.localeOf(context));
    return IgnorePointer(
      child: Semantics(
        label: semanticLabel ?? navigationBadgeDescription(badge, s),
        child: ExcludeSemantics(
          child: label == null ? mark(glyph: glyph) : mark(text: label),
        ),
      ),
    );
  }
}

class NavigationBadgeIcon extends StatelessWidget {
  const NavigationBadgeIcon({
    super.key,
    required this.child,
    this.badge,
    this.offset = Offset.zero,
  });
  final Widget child;
  final NavigationBadge? badge;
  final Offset offset;

  @override
  Widget build(BuildContext context) {
    final style = ClientAppearance.of(context).badges;
    if (badge == null || !badge!.visible || !style.visible) return child;
    return Stack(
      clipBehavior: Clip.none,
      children: [
        child,
        Positioned(
          top: style.offsetY + offset.dy,
          right: -style.offsetX - offset.dx,
          child: NavigationBadgeLabel(badge: badge!),
        ),
      ],
    );
  }
}
