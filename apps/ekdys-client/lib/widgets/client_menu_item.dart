import 'package:material_ui/material_ui.dart';

import '../navigation/navigation_badge.dart';
import 'navigation/navigation_badge.dart';

/// MenuAnchor mounts its overlay children only while open.
List<Widget> deferredMenuItems(List<Widget> Function() items) => [
  Builder(
    builder: (_) => Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: items(),
    ),
  ),
];

PopupMenuItem<T> clientMenuItem<T>(
  BuildContext context,
  T action,
  IconData icon,
  String label, {
  String? key,
  bool enabled = true,
  double height = 44,
  bool destructive = false,
}) {
  final colors = Theme.of(context).colorScheme;
  final color = !enabled
      ? Theme.of(context).disabledColor
      : destructive
      ? colors.error
      : null;
  return PopupMenuItem(
    key: key == null ? null : ValueKey(key),
    value: action,
    height: height,
    enabled: enabled,
    padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
    child: Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Icon(icon, size: 18, color: color ?? colors.onSurfaceVariant),
        const SizedBox(width: 10),
        Flexible(
          child: Text(label, style: TextStyle(color: color)),
        ),
      ],
    ),
  );
}

class NavigationMenuItem extends StatelessWidget {
  const NavigationMenuItem({
    super.key,
    required this.leading,
    required this.label,
    required this.onPressed,
    this.badge,
  });

  final Widget leading;
  final String label;
  final VoidCallback onPressed;
  final NavigationBadge? badge;

  @override
  Widget build(BuildContext context) => MenuItemButton(
    onPressed: onPressed,
    leadingIcon: leading,
    child: Row(
      children: [
        Expanded(
          child: Text(label, maxLines: 2, overflow: TextOverflow.ellipsis),
        ),
        if (badge case final indicator?) ...[
          const SizedBox(width: 12),
          NavigationBadgeLabel(badge: indicator),
        ],
      ],
    ),
  );
}
