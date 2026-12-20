import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import 'settings_action_button.dart';

/// In landscape the preview button and both modes move into the title row
/// so a short window never loses the way back to its draft.
class ThemeEditorToolbar extends StatelessWidget {
  const ThemeEditorToolbar({
    super.key,
    required this.strings,
    required this.brightness,
    required this.preview,
    required this.short,
    required this.onToggle,
    required this.onMode,
    required this.onReset,
    required this.onClose,
  });

  final ClientStrings strings;
  final Brightness brightness;
  final bool preview;
  final bool short;
  final VoidCallback? onToggle;
  final ValueChanged<Brightness>? onMode;
  final VoidCallback? onReset;
  final VoidCallback? onClose;

  String get _toggleLabel =>
      preview ? strings.themeHidePreview : strings.themePreview;

  Widget _toggle(bool iconOnly) {
    const key = ValueKey('theme-toggle-preview');
    final icon = Icon(
      preview ? Icons.visibility_off_outlined : Icons.visibility_outlined,
      size: 18,
    );
    return Semantics(
      toggled: preview,
      child: iconOnly
          ? IconButton(
              key: key,
              tooltip: _toggleLabel,
              onPressed: onToggle,
              icon: icon,
            )
          : TextButton.icon(
              key: key,
              icon: icon,
              onPressed: onToggle,
              label: Text(
                _toggleLabel,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
            ),
    );
  }

  List<Widget> _modes(BuildContext context) => [
    for (final (mode, label, icon) in [
      (Brightness.light, strings.light, Icons.light_mode_outlined),
      (Brightness.dark, strings.dark, Icons.dark_mode_outlined),
    ])
      IconButton(
        key: ValueKey('theme-preview-${mode.name}'),
        tooltip: label,
        isSelected: brightness == mode,
        onPressed: onMode == null ? null : () => onMode!(mode),
        icon: Icon(icon),
        style: brightness == mode
            ? IconButton.styleFrom(
                backgroundColor: Theme.of(context)
                    .colorScheme
                    .secondaryContainer,
              )
            : null,
      ),
  ];

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final actions = [
      IconButton(
        key: const ValueKey('theme-reset-edit'),
        tooltip: strings.themeResetEdit,
        onPressed: onReset,
        icon: const Icon(Icons.restart_alt_rounded),
      ),
      IconButton(
        key: const ValueKey('theme-cancel'),
        tooltip: strings.cancel,
        onPressed: onClose,
        icon: const Icon(Icons.close_rounded),
      ),
    ];
    final title = Text(
      strings.themeEditorTitle,
      style: theme.textTheme.titleLarge,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
    );
    return LayoutBuilder(
      builder: (context, bounds) {
        final scaler = MediaQuery.textScalerOf(context);
        final modes = _modes(context);
        final labelWidth = SettingsActionButton.labelledWidth(
          context,
          label: _toggleLabel,
          style: theme.textButtonTheme.style,
          enabled: onToggle != null,
          defaultPadding: 24,
        );
        if (short) {
          final available = bounds.maxWidth - 4 * kMinInteractiveDimension - 16;
          final titleScale =
              scaler.scale(theme.textTheme.titleLarge!.fontSize!) / 22;
          return Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
            child: Row(
              children: [
                if (available >= 152 * titleScale + labelWidth)
                  Expanded(child: title)
                else
                  const Spacer(),
                _toggle(available < labelWidth),
                ...modes,
                ...actions,
              ],
            ),
          );
        }
        final compact =
            bounds.maxWidth < 2 * kMinInteractiveDimension + labelWidth + 24;
        return Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Padding(
              padding: const EdgeInsetsDirectional.fromSTEB(20, 8, 8, 8),
              child: Row(
                children: [
                  Expanded(child: title),
                  ...actions,
                ],
              ),
            ),
            const Divider(height: 1),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
              child: Row(
                children: [
                  Expanded(
                    child: Align(
                      alignment: AlignmentDirectional.centerStart,
                      child: _toggle(compact),
                    ),
                  ),
                  ...modes,
                ],
              ),
            ),
          ],
        );
      },
    );
  }
}
