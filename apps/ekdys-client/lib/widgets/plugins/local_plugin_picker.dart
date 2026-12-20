import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_inspection.dart';
import '../../platform/plugin_file_picker.dart';
import '../../l10n/locale.dart';
import '../../strings.dart';

class LocalPluginPicker extends StatelessWidget {
  const LocalPluginPicker({
    super.key,
    required this.strings,
    required this.selection,
    required this.directory,
    required this.onChoose,
    required this.onRemove,
  });

  final ClientStrings strings;
  final SelectedPlugin? selection;
  final PluginDirectorySelection? directory;
  final void Function({bool folder})? onChoose;
  final VoidCallback? onRemove;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final separate =
        directory == PluginDirectorySelection.path ||
        directory == PluginDirectorySelection.folder;
    final choose = onChoose;
    final selected = selection;
    Widget row(
      IconData icon,
      String title,
      String detail, {
      bool folder = false,
    }) => InkWell(
      onTap: choose == null ? null : () => choose(folder: folder),
      child: Padding(
        padding: const EdgeInsetsDirectional.fromSTEB(16, 12, 8, 12),
        child: Row(
          spacing: 12,
          children: [
            Icon(icon, color: colors.primary),
            Expanded(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 2,
                children: [
                  Text(
                    title,
                    style: theme.textTheme.titleSmall,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                  ),
                  Text(
                    detail,
                    style: theme.textTheme.bodySmall?.copyWith(
                      color: colors.onSurfaceVariant,
                    ),
                  ),
                ],
              ),
            ),
            Icon(Icons.chevron_right, color: colors.onSurfaceVariant, size: 20),
          ],
        ),
      ),
    );
    return Material(
      color: colors.surfaceContainerLow,
      borderRadius: BorderRadius.circular(12),
      clipBehavior: Clip.antiAlias,
      child: selected != null
          ? _SelectedPluginRow(
              key: ObjectKey(selected),
              strings: strings,
              selected: selected,
              onRemove: onRemove,
            )
          : separate
          ? Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                row(
                  Icons.insert_drive_file_outlined,
                  strings.choosePluginFile,
                  strings.pluginFileHint,
                ),
                const Divider(height: 1),
                row(
                  Icons.folder_outlined,
                  strings.chooseFolder,
                  strings.pluginDirectoryHint,
                  folder: true,
                ),
              ],
            )
          : row(
              Icons.folder_open_outlined,
              strings.chooseLocalPlugin,
              strings.pluginLocalSelectionHint,
            ),
    );
  }
}

typedef SelectedPlugin = ({
  PluginInspection package,
  String source,
  int? archiveBytes,
});

class _SelectedPluginRow extends StatefulWidget {
  const _SelectedPluginRow({
    super.key,
    required this.strings,
    required this.selected,
    required this.onRemove,
  });

  final ClientStrings strings;
  final SelectedPlugin selected;
  final VoidCallback? onRemove;

  @override
  State<_SelectedPluginRow> createState() => _SelectedPluginRowState();
}

class _SelectedPluginRowState extends State<_SelectedPluginRow> {
  bool _expanded = false;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final s = widget.strings;
    final selected = widget.selected;
    final package = selected.package;
    final label =
        matchLocale(s.localeTag, package.navigationLabels) ??
        package.navigationLabel ??
        package.name;
    final archive = package.archiveSha256 != null;
    final type = archive ? s.pluginArchive : s.pluginDirectory;
    final source = selected.source;
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Padding(
          padding: const EdgeInsetsDirectional.fromSTEB(16, 6, 4, 6),
          child: Row(
            children: [
              Icon(Icons.extension_outlined, color: colors.primary, size: 22),
              const SizedBox(width: 12),
              Expanded(
                child: Text(
                  label,
                  style: theme.textTheme.titleMedium,
                  maxLines: _expanded ? null : 1,
                  overflow: _expanded ? null : TextOverflow.ellipsis,
                ),
              ),
              Semantics(
                expanded: _expanded,
                child: IconButton(
                  tooltip: _expanded
                      ? s.hidePluginDetails
                      : s.showPluginDetails,
                  icon: const Icon(Icons.error_outline, size: 21),
                  color: _expanded ? colors.primary : colors.onSurfaceVariant,
                  onPressed: () => setState(() => _expanded = !_expanded),
                ),
              ),
              IconButton(
                tooltip: s.remove,
                icon: const Icon(Icons.close, size: 19),
                onPressed: widget.onRemove,
              ),
            ],
          ),
        ),
        if (_expanded) ...[
          const Divider(height: 1, indent: 16, endIndent: 16),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 12),
            child: Column(
              spacing: 8,
              children: [
                for (final (title, value) in [
                  if (label != package.name)
                    (s.pluginPackageName, package.name),
                  (s.pluginVersion, package.version),
                  if (selected.archiveBytes case final bytes?)
                    (s.pluginFileSize, s.storageSize(bytes))
                  else
                    (s.pluginContentSize, s.storageSize(package.packageBytes)),
                  (s.pluginSource, source.isEmpty ? type : '$type · $source'),
                ])
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    spacing: 12,
                    children: [
                      Flexible(
                        flex: 2,
                        fit: FlexFit.tight,
                        child: Text(
                          title,
                          style: theme.textTheme.bodySmall?.copyWith(
                            color: colors.onSurfaceVariant,
                          ),
                        ),
                      ),
                      Expanded(
                        flex: 5,
                        child: Text(
                          value,
                          textAlign: TextAlign.end,
                          style: theme.textTheme.bodySmall,
                        ),
                      ),
                    ],
                  ),
              ],
            ),
          ),
        ],
      ],
    );
  }
}
