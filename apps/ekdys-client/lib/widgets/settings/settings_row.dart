import 'package:material_ui/material_ui.dart';

import '../../theme/theme.dart';
import '../help_label.dart';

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
    final inline = Row(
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
    return ConstrainedBox(
      constraints: BoxConstraints(
        minHeight: ClientAppearance.of(context).layout.rowHeight,
      ),
      child: wideControl && stackOnNarrow
          ? LayoutBuilder(
              builder: (context, bounds) {
                if (bounds.maxWidth >=
                    MediaQuery.textScalerOf(context).scale(440)) {
                  return inline;
                }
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
              },
            )
          : inline,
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
    this.title,
    this.detail,
    this.help,
    this.helpNeedsAttention = false,
    required this.value,
    required this.onChanged,
  });

  final Key switchKey;
  final IconData? icon;
  final Widget? leading;
  final String label;
  final Widget? title;
  final Widget? detail;
  final String? help;
  final bool helpNeedsAttention;
  final bool value;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) {
    return SettingsRow(
      icon: icon,
      leading: leading,
      compactControl: true,
      label: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          HelpLabel(
            message: help,
            needsAttention: helpNeedsAttention,
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 11),
              child: title ?? Text(label),
            ),
          ),
          if (detail case final status?)
            DefaultTextStyle.merge(
              style: Theme.of(context).textTheme.bodySmall,
              child: status,
            ),
        ],
      ),
      control: Semantics(
        label: label,
        child: Switch(key: switchKey, value: value, onChanged: onChanged),
      ),
    );
  }
}
