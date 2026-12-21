import 'dart:typed_data';

import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:material_ui/material_ui.dart';

import '../../theme/theme.dart';
import '../../theme/theme_controls.dart';
import '../../theme/theme_assets.dart';
import '../../display_text.dart';
import '../../navigation/navigation_badge.dart';
import '../../strings.dart';
import 'navigation_badge.dart';
import '../overflow_label.dart';

String navigationIconText(String label) {
  return titleInitial(label);
}

/// Host-created presentation data; callbacks never come from plugin code.
class NavigationItem {
  NavigationItem({
    required this.id,
    this.icon,
    this.logo,
    required String label,
    required this.onPressed,
    this.selected = false,
    this.badge,
  }) : label = displayTitle(label);

  final String id;
  final IconData? icon;
  final ValueListenable<Uint8List?>? logo;
  final String label;
  final VoidCallback onPressed;
  final bool selected;
  final NavigationBadge? badge;
}

class NavigationGraphic extends StatelessWidget {
  const NavigationGraphic({
    super.key,
    required this.id,
    required this.label,
    required this.size,
    this.icon,
    this.logo,
  });

  NavigationGraphic.item(NavigationItem item, {Key? key, required double size})
    : this(
        key: key,
        id: item.id,
        label: item.label,
        icon: item.icon,
        logo: item.logo,
        size: size,
      );

  final String id;
  final String label;
  final IconData? icon;
  final ValueListenable<Uint8List?>? logo;
  final double size;

  @override
  Widget build(BuildContext context) {
    final foreground =
        IconTheme.of(context).color ??
        Theme.of(context).colorScheme.onSurfaceVariant;
    final fallback = icon != null
        ? Icon(icon, size: size)
        : ExcludeSemantics(
            child: Container(
              width: size,
              height: size,
              alignment: Alignment.center,
              padding: const EdgeInsets.all(3),
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                border: Border.all(color: foreground),
              ),
              child: FittedBox(
                fit: BoxFit.scaleDown,
                child: Text(
                  navigationIconText(label),
                  maxLines: 1,
                  softWrap: false,
                  style: TextStyle(
                    color: foreground,
                    fontSize: size * 2 / 3,
                    fontWeight: FontWeight.w700,
                  ),
                ),
              ),
            ),
          );
    final source = logo;
    final defaultGraphic = source == null
        ? fallback
        : ValueListenableBuilder<Uint8List?>(
            valueListenable: source,
            builder: (_, bytes, _) => bytes == null
                ? fallback
                : Image.memory(
                    bytes,
                    width: size,
                    height: size,
                    excludeFromSemantics: true,
                    errorBuilder: (_, _, _) => fallback,
                  ),
          );
    final path = ClientAppearance.of(context).images[id];
    return path == null
        ? defaultGraphic
        : ThemeImage(path: path, size: size, fallback: defaultGraphic);
  }
}

/// Shared geometry keeps icons, avatars and labels on the same navigation grid.
class NavigationEntry extends StatelessWidget {
  static const minimumExtent = 48.0;

  const NavigationEntry({
    super.key,
    required this.leading,
    required this.label,
    required this.onPressed,
    this.compact = false,
    this.stacked = false,
    this.iconOnly = false,
    this.selected,
    this.tooltipTriggerMode = TooltipTriggerMode.longPress,
    this.badge,
    this.pinnedLabel,
  });

  final Widget leading;
  final String label;
  final VoidCallback onPressed;
  final bool compact;
  final bool stacked;
  final bool iconOnly;
  final bool? selected;
  final TooltipTriggerMode tooltipTriggerMode;
  final NavigationBadge? badge;
  final String? pinnedLabel;

  static TextStyle _labelStyle(
    BuildContext context, {
    required bool stacked,
    bool selected = false,
  }) {
    final text = Theme.of(context).textTheme;
    final appearance = ClientAppearance.of(context);
    final navigation = appearance.navigation;
    return (stacked ? text.labelSmall : text.bodyMedium)!.copyWith(
      fontSize:
          (stacked ? navigation.bottomLabelSize : navigation.labelSize) *
          appearance.fontScale,
      letterSpacing: 0,
      fontWeight: selected ? FontWeight.w600 : FontWeight.w500,
    );
  }

  static double heightFor(
    BuildContext context, {
    bool compact = false,
    bool stacked = false,
  }) {
    if (compact && !stacked) return minimumExtent;
    final style = _labelStyle(context, stacked: stacked);
    final labelHeight =
        MediaQuery.textScalerOf(context).scale(style.fontSize!) *
        (style.height ?? 1.4);
    final contentHeight = stacked
        ? 36 + labelHeight
        : labelHeight > 32
        ? labelHeight
        : 32.0;
    return (contentHeight + 16).ceilToDouble();
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final appearance = ClientAppearance.of(context);
    final navigation = appearance.navigation;
    final style = appearance.controls['navigation'];
    final fill =
        (selected == true ? style.color('selectedBackground') : null) ??
        style.color('background');
    final foreground =
        contrastForeground(
          style.color(selected == true ? 'selectedForeground' : 'foreground'),
          fill,
        ) ??
        (selected == true
            ? appearance.highlight(Theme.of(context))
            : colors.onSurfaceVariant);
    final background = fill ?? Colors.transparent;
    final indicator = badge;
    final hasBadge = appearance.badges.visible && indicator?.visible == true;
    final hint = hasBadge
        ? '$label · ${navigationBadgeDescription(indicator!, ClientStrings.resolve(Localizations.localeOf(context)))}'
        : label;
    final icon = NavigationBadgeIcon(
      badge: badge,
      child: SizedBox.square(
        dimension: 32,
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            Center(child: leading),
            if (pinnedLabel != null)
              PositionedDirectional(
                start: -2,
                bottom: -2,
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    color: colors.surfaceContainerLow,
                    shape: BoxShape.circle,
                  ),
                  child: Padding(
                    padding: const EdgeInsets.all(2),
                    child: Icon(
                      Icons.push_pin_rounded,
                      key: const ValueKey('navigation-pin-indicator'),
                      size: 11,
                      semanticLabel: pinnedLabel,
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
    final button = TextButton(
      onPressed: onPressed,
      style:
          TextButton.styleFrom(
            minimumSize: Size(
              minimumExtent,
              heightFor(context, compact: compact, stacked: stacked),
            ),
            padding: EdgeInsets.symmetric(
              horizontal: stacked ? 4 : (compact ? 8 : 12),
              vertical: 8,
            ),
            foregroundColor: foreground,
            backgroundColor: background,
            textStyle: _labelStyle(
              context,
              stacked: stacked,
              selected: selected == true,
            ),
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(navigation.radius),
            ),
          ).copyWith(
            foregroundColor: interactionColor(
              style,
              'Foreground',
              idle: foreground,
            ),
            overlayColor: interactionColor(style, 'Background'),
          ),
      child: iconOnly
          ? icon
          : stacked
          ? Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                icon,
                const SizedBox(height: 4),
                OverflowLabel(label, textAlign: TextAlign.center),
              ],
            )
          : compact
          ? icon
          : Row(
              children: [
                icon,
                const SizedBox(width: 12),
                Expanded(child: OverflowLabel(label)),
              ],
            ),
    );
    return Semantics(
      selected: selected,
      child: hasBadge || iconOnly || (compact && !stacked)
          ? Tooltip(
              message: hint,
              triggerMode: tooltipTriggerMode,
              excludeFromSemantics: hasBadge,
              child: button,
            )
          : button,
    );
  }
}
