import 'package:material_ui/material_ui.dart';

import '../../theme/theme.dart';
import '../../strings.dart';

/// Shared responsive card and theme for server and local plugin lists.
class PluginListCard extends StatelessWidget {
  const PluginListCard({
    super.key,
    required this.cardKey,
    required this.active,
    required this.identity,
    required this.actions,
    this.footer,
    this.highlighted = false,
  });

  final Key cardKey;
  final bool active;
  final Widget identity;
  final Widget actions;
  final Widget? footer;
  final bool highlighted;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final style = ClientAppearance.of(context)
        .controlsFor(theme.brightness)['pluginList'];
    final background = style.color('background') ?? colors.surfaceContainerLow;
    return Padding(
      padding: EdgeInsets.only(bottom: style.number('spacing') ?? 10),
      child: Card(
        key: cardKey,
        margin: EdgeInsets.zero,
        color: highlighted
            ? Color.alphaBlend(
                colors.primary.withValues(alpha: 0.10),
                background,
              )
            : style.color('background'),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(style.number('radius') ?? 12),
          side: BorderSide(
            color: highlighted
                ? colors.primary
                : active
                ? style.color('activeBorder') ?? colors.primary
                : style.color('border') ?? colors.outlineVariant,
            width: highlighted
                ? 2
                : style.number('borderWidth') ?? (active ? 1.5 : 1),
          ),
        ),
        child: Padding(
          padding: EdgeInsets.symmetric(
            horizontal: style.number('paddingHorizontal') ?? 16,
            vertical: style.number('paddingVertical') ?? 10,
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              LayoutBuilder(
                builder: (context, bounds) {
                  final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
                  if (bounds.maxWidth >= 440 * scale) {
                    return Row(
                      children: [
                        Expanded(child: identity),
                        const SizedBox(width: 12),
                        actions,
                      ],
                    );
                  }
                  return Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      identity,
                      const SizedBox(height: 6),
                      Align(
                        alignment: AlignmentDirectional.centerEnd,
                        child: actions,
                      ),
                    ],
                  );
                },
              ),
              ?footer,
            ],
          ),
        ),
      ),
    );
  }
}

class PluginSwitch extends StatelessWidget {
  const PluginSwitch({
    super.key,
    required this.switchKey,
    required this.active,
    required this.strings,
    required this.onChanged,
  });
  final Key switchKey;
  final bool active;
  final ClientStrings strings;
  final ValueChanged<bool>? onChanged;
  @override
  Widget build(BuildContext context) => Tooltip(
    message: active ? strings.disablePlugin : strings.enablePlugin,
    child: Switch(key: switchKey, value: active, onChanged: onChanged),
  );
}
