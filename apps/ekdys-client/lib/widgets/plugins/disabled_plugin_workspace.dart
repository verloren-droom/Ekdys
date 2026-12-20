import 'dart:typed_data';

import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import '../navigation/navigation_entry.dart';

class DisabledPluginWorkspace extends StatelessWidget {
  const DisabledPluginWorkspace({
    super.key,
    required this.id,
    required this.title,
    required this.logo,
    required this.strings,
    required this.onOpenManagement,
  });

  final String id;
  final String title;
  final ValueListenable<Uint8List?>? logo;
  final ClientStrings strings;
  final VoidCallback? onOpenManagement;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return Center(
      child: SingleChildScrollView(
        primary: false,
        padding: const EdgeInsets.all(16),
        child: SizedBox(
          width: 384,
          child: DecoratedBox(
            decoration: BoxDecoration(
              color: colors.surfaceContainerLow,
              borderRadius: BorderRadius.circular(20),
              border: Border.all(color: colors.outlineVariant),
            ),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 24),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Container(
                    width: 60,
                    height: 60,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(
                      color: colors.secondaryContainer,
                      borderRadius: BorderRadius.circular(16),
                    ),
                    child: IconTheme(
                      data: IconThemeData(color: colors.onSecondaryContainer),
                      child: NavigationGraphic(
                        id: id,
                        label: title,
                        logo: logo,
                        size: 36,
                      ),
                    ),
                  ),
                  const SizedBox(height: 14),
                  Semantics(
                    header: true,
                    child: Text(
                      title,
                      textAlign: TextAlign.center,
                      style: theme.textTheme.titleLarge,
                    ),
                  ),
                  const SizedBox(height: 4),
                  Text(
                    onOpenManagement == null
                        ? strings.pluginRuntimeUnsupported
                        : strings.pluginDisabled,
                    textAlign: TextAlign.center,
                    style: theme.textTheme.bodyMedium?.copyWith(
                      color: colors.onSurfaceVariant,
                    ),
                  ),
                  if (onOpenManagement != null) ...[
                    const SizedBox(height: 20),
                    FilledButton.icon(
                      key: ValueKey('workspace-enable-$id'),
                      onPressed: onOpenManagement,
                      icon: const Icon(
                        Icons.power_settings_new_rounded,
                        size: 18,
                      ),
                      label: Text(
                        strings.goEnablePlugin,
                        textAlign: TextAlign.center,
                      ),
                    ),
                  ],
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
