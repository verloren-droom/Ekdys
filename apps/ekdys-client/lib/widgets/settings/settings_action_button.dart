import 'package:material_ui/material_ui.dart';

class SettingsActionButton extends StatelessWidget {
  const SettingsActionButton({
    super.key,
    required this.label,
    required this.onPressed,
    required this.icon,
    this.compact,
    this.tooltip,
  });

  const SettingsActionButton.importFile({
    super.key,
    required this.label,
    required this.onPressed,
    required this.compact,
  }) : icon = const Icon(Icons.file_open_outlined, size: 18),
       tooltip = null;

  final String label;
  final VoidCallback? onPressed;
  final Widget icon;
  final bool? compact;
  final String? tooltip;

  @override
  Widget build(BuildContext context) {
    final iconOnly = compact;
    if (iconOnly != null) return _button(iconOnly);
    return LayoutBuilder(
      builder: (context, bounds) =>
          _button(bounds.maxWidth < _labelledWidth(context)),
    );
  }

  double _labelledWidth(BuildContext context) {
    final style = OutlinedButtonTheme.of(context).style;
    final states = {if (onPressed == null) WidgetState.disabled};
    var textStyle =
        style?.textStyle?.resolve(states) ??
        Theme.of(context).textTheme.labelLarge;
    if (MediaQuery.boldTextOf(context)) {
      textStyle = textStyle?.copyWith(fontWeight: FontWeight.bold);
    }
    final text = TextPainter(
      text: TextSpan(text: label, style: textStyle),
      textScaler: MediaQuery.textScalerOf(context),
      textDirection: Directionality.of(context),
      locale: Localizations.maybeLocaleOf(context),
      maxLines: 1,
    )..layout();
    final padding = style?.padding?.resolve(states)?.horizontal ?? 48;
    // Allow 18 for the icon and 8 for the label gap.
    final width = text.width.ceilToDouble() + padding + 26;
    text.dispose();
    return width;
  }

  Widget _button(bool iconOnly) {
    return iconOnly
        ? IconButton.outlined(
            icon: icon,
            tooltip: tooltip ?? label,
            onPressed: onPressed,
          )
        : OutlinedButton.icon(
            icon: icon,
            label: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis),
            onPressed: onPressed,
          );
  }
}
