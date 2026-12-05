import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_metadata.dart';
import '../../strings.dart';
import 'plugin_permission_list.dart';
import 'plugin_package_dialogs.dart';

class PluginConsentDialog extends StatefulWidget {
  const PluginConsentDialog({
    super.key,
    required this.plugin,
    required this.permissions,
    required this.lifetimeSeconds,
    required this.strings,
    this.pluginLabel,
    this.initialGrants,
    this.initialRemember = false,
    this.onRemember,
    this.onRevoke,
    this.storageHint,
  });

  final Set<String>? initialGrants;
  final bool initialRemember;
  final String plugin;
  final String? pluginLabel;
  final ValueChanged<bool>? onRemember;
  final VoidCallback? onRevoke;
  final String? storageHint;
  final List<PluginPermission> permissions;
  final int lifetimeSeconds;
  final ClientStrings strings;

  @override
  State<PluginConsentDialog> createState() => _PluginConsentDialogState();
}

class _PluginConsentDialogState extends State<PluginConsentDialog> {
  late final Set<String> _selected = {
    for (final permission in widget.permissions)
      if (widget.initialGrants?.contains(permission.capability) ??
          permission.required)
        permission.capability,
  };
  late bool _remember = widget.onRemember != null && widget.initialRemember;

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final canEnable = widget.permissions.every(
      (permission) =>
          !permission.required || _selected.contains(permission.capability),
    );
    final rememberSelection = _selected.isNotEmpty && _remember;
    final name = widget.pluginLabel ?? widget.plugin;
    final colors = theme.colorScheme;
    return AlertDialog(
      title: PluginDialogTitle(
        title: s.permission,
        icon: Icons.shield_outlined,
        subtitle: Tooltip(message: widget.plugin, child: Text(name)),
      ),
      scrollable: true,
      insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 20),
      contentPadding: const EdgeInsets.fromLTRB(24, 8, 24, 0),
      content: SizedBox(
        width: 400,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          mainAxisSize: MainAxisSize.min,
          children: [
            if (widget.permissions.length > 1)
              Wrap(
                alignment: WrapAlignment.end,
                spacing: 4,
                children: [
                  TextButton(
                    key: const ValueKey('permissions-select-all'),
                    onPressed: _selected.length == widget.permissions.length
                        ? null
                        : () => setState(() {
                            _selected.addAll(
                              widget.permissions.map(
                                (permission) => permission.capability,
                              ),
                            );
                          }),
                    child: Text(s.selectAllPermissions),
                  ),
                  TextButton(
                    key: const ValueKey('permissions-clear-all'),
                    onPressed: _selected.isEmpty
                        ? null
                        : () => setState(_selected.clear),
                    child: Text(s.clearAllPermissions),
                  ),
                ],
              ),
            PluginPermissionList(
              permissions: widget.permissions,
              checked: _selected,
              strings: s,
              onSelect: (id, checked) => setState(() {
                if (checked) {
                  _selected.add(id);
                } else {
                  _selected.remove(id);
                }
              }),
            ),
            const SizedBox(height: 10),
            if (widget.onRemember != null)
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                dense: true,
                controlAffinity: ListTileControlAffinity.leading,
                title: Text(s.permissionRemember),
                value: rememberSelection,
                onChanged: _selected.isEmpty
                    ? null
                    : (value) => setState(() => _remember = value == true),
              ),
            if (!rememberSelection)
              Text(
                s.permissionDuration(widget.lifetimeSeconds),
                style: theme.textTheme.bodySmall,
              ),
            if (widget.storageHint case final hint?)
              Padding(
                padding: const EdgeInsets.only(top: 4),
                child: Text(
                  hint,
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: colors.onSurfaceVariant,
                  ),
                ),
              ),
          ],
        ),
      ),
      actions: [
        if (widget.onRevoke case final revoke?)
          TextButton(
            key: ValueKey('revoke-${widget.plugin}'),
            style: TextButton.styleFrom(foregroundColor: colors.error),
            onPressed: () {
              revoke();
              Navigator.pop(context);
            },
            child: Text(s.revokePluginPermissions),
          ),
        TextButton(
          key: const ValueKey('deny-session'),
          onPressed: () => Navigator.pop(context),
          child: Text(s.cancel),
        ),
        FilledButton(
          key: const ValueKey('allow-session'),
          onPressed: canEnable
              ? () {
                  widget.onRemember?.call(rememberSelection);
                  Navigator.pop(context, _selected.toList());
                }
              : null,
          child: Text(s.confirmPluginEnable),
        ),
      ],
    );
  }
}
