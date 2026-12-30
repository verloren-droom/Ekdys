import 'package:material_ui/material_ui.dart';

/// Keep the help action next to its label, separate from the setting itself.
class HelpLabel extends StatelessWidget {
  const HelpLabel({
    super.key,
    required this.message,
    required this.child,
    this.needsAttention = false,
  });

  final String? message;
  final Widget child;
  final bool needsAttention;

  @override
  Widget build(BuildContext context) {
    final message = this.message;
    if (message == null) return child;
    const inset = 16.0;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Flexible(child: child),
        MenuAnchor(
          alignmentOffset: const Offset(-inset, 0),
          consumeOutsideTap: true,
          style: const MenuStyle(
            backgroundColor: WidgetStatePropertyAll(Colors.transparent),
            surfaceTintColor: WidgetStatePropertyAll(Colors.transparent),
            elevation: WidgetStatePropertyAll(0),
            padding: WidgetStatePropertyAll(EdgeInsets.zero),
          ),
          menuChildren: [
            // Keep the bubble inset even when the menu reaches a screen edge.
            Container(
              margin: const EdgeInsets.symmetric(
                horizontal: inset,
                vertical: 4,
              ),
              constraints: const BoxConstraints(maxWidth: 280),
              decoration: BoxDecoration(
                color: colors.inverseSurface,
                borderRadius: BorderRadius.circular(12),
              ),
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 11),
              child: Semantics(
                liveRegion: true,
                child: Text(
                  message,
                  style: theme.textTheme.bodyMedium?.copyWith(
                    color: colors.onInverseSurface,
                  ),
                ),
              ),
            ),
          ],
          builder: (context, controller, _) => Semantics(
            liveRegion: needsAttention,
            expanded: controller.isOpen,
            child: IconButton(
              tooltip: message,
              isSelected: controller.isOpen,
              icon: Icon(
                needsAttention
                    ? Icons.error_outline_rounded
                    : Icons.help_outline_rounded,
                size: 18,
              ),
              selectedIcon: Icon(
                needsAttention ? Icons.error_rounded : Icons.help_rounded,
                size: 18,
              ),
              style: IconButton.styleFrom(
                minimumSize: const Size.square(44),
                foregroundColor: needsAttention
                    ? colors.tertiary
                    : colors.onSurfaceVariant,
              ),
              onPressed: () =>
                  controller.isOpen ? controller.close() : controller.open(),
            ),
          ),
        ),
      ],
    );
  }
}
