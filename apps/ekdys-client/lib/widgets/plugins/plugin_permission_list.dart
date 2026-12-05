import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_metadata.dart';
import '../../display_text.dart';
import '../../strings.dart';

/// Builds additional permission text only for the expanded row.
class PluginPermissionList extends StatefulWidget {
  const PluginPermissionList({
    super.key,
    required this.permissions,
    required this.checked,
    required this.strings,
    required this.onSelect,
  });

  final List<PluginPermission> permissions;
  final Set<String> checked;
  final ClientStrings strings;
  final void Function(String capability, bool checked) onSelect;

  @override
  State<PluginPermissionList> createState() => _PluginPermissionListState();
}

class _PluginPermissionListState extends State<PluginPermissionList> {
  String? _expanded;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Material(
      color: colors.surfaceContainerLow,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(12),
        side: BorderSide(color: colors.outlineVariant),
      ),
      clipBehavior: Clip.antiAlias,
      child: Column(
        children: [
          for (final (i, permission) in widget.permissions.indexed) ...[
            if (i > 0) const Divider(height: 1),
            _row(context, permission),
          ],
        ],
      ),
    );
  }

  Widget _row(BuildContext context, PluginPermission permission) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final secondary = theme.textTheme.bodySmall?.copyWith(
      color: colors.onSurfaceVariant,
    );
    final id = permission.capability;
    final text = s.permissionText(visibleManifestText(id));
    final expanded = _expanded == id;
    final checked = widget.checked.contains(id);
    final title = Text(text.name, style: theme.textTheme.titleSmall);
    final summary = Wrap(
      spacing: 8,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [
        title,
        Text(
          permission.required ? s.requiredPermission : s.optionalPermission,
          style: secondary,
        ),
      ],
    );
    void toggle() => setState(() => _expanded = expanded ? null : id);
    final material = MaterialLocalizations.of(context);
    final expand = IconButton(
      key: ValueKey('permission-details-$id'),
      tooltip:
          '${text.name} · ${expanded ? material.expandedIconTapHint : material.collapsedIconTapHint}',
      onPressed: toggle,
      icon: Icon(expanded ? Icons.expand_less : Icons.expand_more, size: 20),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Expanded(
              child: CheckboxListTile(
                key: ValueKey('permission-$id'),
                value: checked,
                onChanged: (value) => widget.onSelect(id, value == true),
                controlAffinity: ListTileControlAffinity.leading,
                contentPadding: const EdgeInsetsDirectional.only(start: 8),
                dense: true,
                title: summary,
              ),
            ),
            Semantics(expanded: expanded, child: expand),
          ],
        ),
        if (expanded)
          Padding(
            padding: const EdgeInsetsDirectional.fromSTEB(14, 0, 14, 12),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              spacing: 4,
              children: [
                Text(text.description, style: theme.textTheme.bodyMedium),
                Text(
                  s.permissionScope(visibleManifestText(permission.scope)),
                  style: secondary,
                ),
                Text(
                  s.permissionPurpose(visibleManifestText(permission.purpose)),
                  style: secondary,
                ),
              ],
            ),
          ),
      ],
    );
  }
}
