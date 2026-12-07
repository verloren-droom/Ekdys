import 'package:material_ui/material_ui.dart';

/// Aligns settings icons, titles and controls across cards. Compound controls
/// get their own line when the available width or text scale calls for it.
class SettingsRow extends StatelessWidget {
  const SettingsRow({
    super.key,
    this.icon,
    this.leading,
    required this.label,
    required this.control,
    this.wideControl = false,
    this.compactControl = false,
    this.stackOnNarrow = true,
  }) : assert(icon == null || leading == null);

  final IconData? icon;
  final Widget? leading;
  final Widget label;
  final Widget control;
  final bool wideControl;
  final bool compactControl;
  final bool stackOnNarrow;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final title = DefaultTextStyle.merge(
      style: theme.textTheme.titleSmall?.copyWith(fontWeight: FontWeight.w400),
      child: label,
    );
    final leadingWidgets = [
      if (leading != null || icon != null) ...[
        ExcludeSemantics(
          child:
              leading ??
              Icon(icon, size: 20, color: theme.colorScheme.onSurfaceVariant),
        ),
        const SizedBox(width: 12),
      ],
    ];
    final heading = Row(
      children: [
        ...leadingWidgets,
        Expanded(child: title),
      ],
    );
    return ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 48),
      child: LayoutBuilder(
        builder: (context, bounds) {
          if (wideControl &&
              stackOnNarrow &&
              bounds.maxWidth < MediaQuery.textScalerOf(context).scale(440)) {
            return Padding(
              padding: const EdgeInsets.symmetric(vertical: 6),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  heading,
                  const SizedBox(height: 6),
                  Align(
                    alignment: AlignmentDirectional.centerEnd,
                    child: control,
                  ),
                ],
              ),
            );
          }
          return Row(
            mainAxisAlignment: MainAxisAlignment.spaceBetween,
            children: [
              Expanded(child: heading),
              const SizedBox(width: 12),
              if (compactControl)
                control
              else
                Flexible(flex: wideControl ? 2 : 1, child: control),
            ],
          );
        },
      ),
    );
  }
}

class SettingsSwitchRow extends StatelessWidget {
  const SettingsSwitchRow({
    super.key,
    required this.switchKey,
    this.icon,
    this.leading,
    required this.label,
    this.detail,
    this.help,
    this.helpDetail,
    this.helpNeedsAttention = false,
    required this.value,
    required this.onChanged,
  });

  final Key switchKey;
  final IconData? icon;
  final Widget? leading;
  final String label;
  final Widget? detail;
  final String? help;
  final String? helpDetail;
  final bool helpNeedsAttention;
  final bool value;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) {
    final update = onChanged;
    final colors = Theme.of(context).colorScheme;
    return SettingsRow(
      icon: icon,
      leading: leading,
      compactControl: true,
      label: Row(
        children: [
          Flexible(
            child: InkWell(
              canRequestFocus: false,
              excludeFromSemantics: true,
              borderRadius: BorderRadius.circular(8),
              hoverColor: colors.onSurface.withValues(alpha: 0.06),
              highlightColor: colors.onSurface.withValues(alpha: 0.10),
              splashFactory: NoSplash.splashFactory,
              onTap: update == null ? null : () => update(!value),
              child: Padding(
                padding: const EdgeInsets.symmetric(vertical: 11),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(label),
                    if (detail case final status?)
                      DefaultTextStyle.merge(
                        style: Theme.of(context).textTheme.bodySmall,
                        child: status,
                      ),
                  ],
                ),
              ),
            ),
          ),
          if (help case final message?)
            _SettingsHelpButton(
              key: ValueKey((switchKey, 'help')),
              message: message,
              detail: helpDetail,
              needsAttention: helpNeedsAttention,
            ),
        ],
      ),
      control: Semantics(
        label: label,
        child: Switch(key: switchKey, value: value, onChanged: update),
      ),
    );
  }
}

class _SettingsHelpButton extends StatelessWidget {
  const _SettingsHelpButton({
    super.key,
    required this.message,
    required this.detail,
    required this.needsAttention,
  });

  final String message;
  final String? detail;
  final bool needsAttention;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return MenuAnchor(
      alignmentOffset: const Offset(0, 2),
      consumeOutsideTap: true,
      style: MenuStyle(
        backgroundColor: WidgetStatePropertyAll(colors.surfaceContainerHigh),
        surfaceTintColor: const WidgetStatePropertyAll(Colors.transparent),
        elevation: const WidgetStatePropertyAll(2),
        shadowColor: WidgetStatePropertyAll(
          colors.shadow.withValues(alpha: 0.18),
        ),
        padding: const WidgetStatePropertyAll(EdgeInsets.zero),
        shape: WidgetStatePropertyAll(
          RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
        ),
        side: WidgetStatePropertyAll(
          BorderSide(color: colors.outlineVariant, width: 0.5),
        ),
      ),
      menuChildren: [
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 260),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 11),
            child: Semantics(
              liveRegion: true,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(message),
                  if (detail case final status?) ...[
                    const SizedBox(height: 8),
                    Text(
                      status,
                      style: TextStyle(color: colors.onSurfaceVariant),
                    ),
                  ],
                ],
              ),
            ),
          ),
        ),
      ],
      builder: (context, controller, _) => Semantics(
        liveRegion: needsAttention,
        child: IconButton(
          tooltip: detail ?? message,
          isSelected: controller.isOpen,
          icon: Icon(
            needsAttention
                ? Icons.error_outline_rounded
                : Icons.help_outline_rounded,
            size: 16,
          ),
          selectedIcon: Icon(
            needsAttention ? Icons.error_rounded : Icons.help_rounded,
            size: 16,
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
    );
  }
}
