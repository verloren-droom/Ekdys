import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import '../../theme/theme.dart';
import '../../theme/theme_assets.dart';
import '../../theme/theme_package.dart';
import '../navigation/navigation_entry.dart';

/// A preview uses the actual navigation, card, input and button themes.
/// No live plugin state or actions are embedded in this sample.
class ThemePreview extends StatelessWidget {
  const ThemePreview({
    super.key,
    required this.data,
    required this.strings,
    required this.name,
    this.picture,
    this.control,
  });

  final ThemeData data;
  final ClientStrings strings;
  final String name;
  final ThemePicture? picture;
  final String? control;

  Widget _sampleControl() {
    final label = Text(
      strings.themePreviewAction,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
    );
    return switch (control) {
      'textButtons' => TextButton(onPressed: () {}, child: label),
      'outlinedButtons' => OutlinedButton(onPressed: () {}, child: label),
      'chips' => Align(
        alignment: AlignmentDirectional.centerStart,
        child: ChoiceChip(label: label, selected: true, onSelected: (_) {}),
      ),
      'switches' => Wrap(
        spacing: 8,
        children: [
          for (final value in [true, false])
            Switch(value: value, onChanged: (_) {}),
        ],
      ),
      _ => FilledButton(onPressed: () {}, child: label),
    };
  }

  @override
  Widget build(BuildContext context) => Theme(
    data: data,
    child: LayoutBuilder(builder: _sample),
  );

  Widget _sample(BuildContext context, BoxConstraints bounds) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final style = data.extension<ClientAppearance>()!.config;
    final layout = style.layout;
    final insets = layout.insets(bounds.maxWidth);
    final bubble = style.controls['conversation'];
    Widget message(bool outgoing) {
      final (background, text) = messageColors(
        bubble,
        colors,
        outgoing: outgoing,
      );
      return Align(
        alignment: outgoing
            ? AlignmentDirectional.centerEnd
            : AlignmentDirectional.centerStart,
        child: DecoratedBox(
          decoration: BoxDecoration(
            color: background,
            borderRadius: BorderRadius.circular(bubble.number('radius') ?? 18),
          ),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
            child: Text(
              outgoing
                  ? strings.themeOutgoingSample
                  : strings.themeIncomingSample,
              style: theme.textTheme.bodyMedium?.copyWith(color: text),
            ),
          ),
        ),
      );
    }

    final title = Text(
      name,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: theme.textTheme.titleMedium,
    );
    return Semantics(
      label: strings.themePreview,
      image: true,
      child: ExcludeSemantics(
        child: ExcludeFocus(
          child: IgnorePointer(
            child: Material(
              key: const ValueKey('theme-preview'),
              color: data.scaffoldBackgroundColor,
              clipBehavior: Clip.antiAlias,
              borderRadius: BorderRadius.circular(18),
              child: Stack(
                children: [
                  Positioned.fill(child: WorkspaceBackdrop(preview: picture)),
                  Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      ColoredBox(
                        color: colors.surfaceContainerLow,
                        child: Padding(
                          padding: const EdgeInsets.symmetric(
                            horizontal: 8,
                            vertical: 4,
                          ),
                          child: Row(
                            children: [
                              Expanded(
                                child: NavigationEntry(
                                  label: strings.settings,
                                  selected: true,
                                  leading: NavigationGraphic(
                                    id: 'settings',
                                    icon: style.icon('settings'),
                                    label: strings.settings,
                                    size: style.navigation.iconSize,
                                  ),
                                  onPressed: () {},
                                ),
                              ),
                              const SizedBox(width: 8),
                              Icon(
                                style.icon('plugins'),
                                color: colors.onSurfaceVariant,
                                size: style.navigation.iconSize,
                              ),
                              const SizedBox(width: 8),
                            ],
                          ),
                        ),
                      ),
                      Padding(
                        padding: insets.page,
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          spacing: layout.sectionGap,
                          children: [
                            Card(
                              child: Padding(
                                padding: insets.section,
                                child: Column(
                                  crossAxisAlignment:
                                      CrossAxisAlignment.stretch,
                                  spacing: 12,
                                  children: [
                                    title,
                                    Text(
                                      strings.themePreviewCaption,
                                      style: theme.textTheme.bodyMedium
                                          ?.copyWith(
                                            color: colors.onSurfaceVariant,
                                          ),
                                    ),
                                    _sampleControl(),
                                  ],
                                ),
                              ),
                            ),
                            ColoredBox(
                              color: style.conversationBackground(colors),
                              child: Column(
                                spacing: layout.sectionGap,
                                children: [message(false), message(true)],
                              ),
                            ),
                            InputDecorator(
                              decoration: const InputDecoration(),
                              child: Text(
                                strings.themePreview,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: theme.textTheme.bodyMedium?.copyWith(
                                  color: colors.onSurfaceVariant,
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
