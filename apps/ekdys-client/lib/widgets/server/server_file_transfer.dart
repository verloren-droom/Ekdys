import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../settings/settings_row.dart';
import 'server_policy_editor.dart';

Future<void> editServerFileLimit(
  BuildContext context,
  AccountConnection connection,
  ClientStrings s,
) => editServerPolicy<ServerFilePolicy>(
  context,
  connection,
  s,
  request: (management, update) =>
      management.fileTransferPolicy(update: update),
  editor: _LimitDialog.new,
  savedMessage: s.operationSaved,
);

class _LimitDialog extends ServerPolicyDialog<ServerFilePolicy> {
  const _LimitDialog(super.strings, super.settings, super.send)
    : super(changedCode: 'file_transfer_policy_changed');

  @override
  ServerPolicyEditor<ServerFilePolicy> createState() => _LimitEditor();
}

class _LimitEditor extends ServerPolicyEditor<ServerFilePolicy> {
  static const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB', 'EiB'];
  final amount = TextEditingController();
  late bool enabled;
  int unit = 0;
  ServerFilePolicy? conflict;

  @override
  bool get hasConflicts => conflict != null;

  @override
  void initState() {
    super.initState();
    _display(original);
  }

  void _display(ServerFilePolicy policy) {
    enabled = policy.enabled;
    unit = 0;
    while (unit + 1 < units.length &&
        policy.maxBytes % (BigInt.one << ((unit + 1) * 10)) == BigInt.zero) {
      unit++;
    }
    amount.text = (policy.maxBytes >> (unit * 10)).toString();
  }

  @override
  void dispose() {
    amount.dispose();
    super.dispose();
  }

  @override
  String? reconcile(
    ServerFilePolicy latest,
    ServerFilePolicy draft, {
    required bool unknown,
  }) {
    final s = widget.strings;
    if (latest.scope != original.scope) {
      _display(latest);
      return s.serverNetworkScopeChanged;
    }
    if (latest.revision < original.revision ||
        latest.revision == original.revision && latest != original) {
      return null;
    }
    // The switch and size represent one policy. Never combine a concurrent
    // change to the size with a local change to the switch.
    bool matches(ServerFilePolicy policy) =>
        latest.enabled == policy.enabled && latest.maxBytes == policy.maxBytes;
    if (!matches(original)) {
      if (!matches(draft)) conflict = draft;
      _display(latest);
    }
    if (!unknown) return s.serverNetworkChanged;
    return matches(draft) ? s.serverNetworkVerified : s.serverNetworkUnknown;
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final bytes = enabled
        ? parseFileTransferBytes(amount.text, shift: unit * 10)
        : original.maxBytes;
    final changed = enabled != original.enabled || bytes != original.maxBytes;
    String describe(ServerFilePolicy policy) =>
        policy.enabled ? '${policy.maxBytes} B' : s.serverFileUnlimited;
    return dialog(
      scope: original.scope,
      title: s.serverFileLimit,
      hint: s.serverFileLimitHint,
      width: 360,
      update: changed && bytes != null
          ? () => (
              scope: original.scope,
              revision: original.revision,
              enabled: enabled,
              maxBytes: bytes,
            )
          : null,
      fields: [
        if (conflict case final draft?)
          ServerPolicyConflicts(
            strings: s,
            fields: [
              (
                label: s.serverFileLimit,
                current: describe(original),
                edited: describe(draft),
              ),
            ],
            useCurrent: () => setState(() => conflict = null),
            useEdits: () => setState(() {
              _display(draft);
              conflict = null;
            }),
          ),
        SettingsSwitchRow(
          switchKey: const ValueKey('server-file-limit-switch'),
          label: s.serverFileLimitSwitch,
          detail: enabled ? null : Text(s.serverFileUnlimited),
          value: enabled,
          onChanged: editable
              ? (value) => setState(() {
                  enabled = value;
                  notice = null;
                })
              : null,
        ),
        if (enabled)
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(
                child: TextField(
                  controller: amount,
                  enabled: editable,
                  keyboardType: TextInputType.number,
                  decoration: InputDecoration(
                    labelText: s.serverFileMaxSize,
                    errorText: bytes == null ? s.serverFileSizeInvalid : null,
                    errorMaxLines: 3,
                  ),
                  onChanged: (_) => setState(() => notice = null),
                ),
              ),
              const SizedBox(width: 12),
              DropdownButton<int>(
                value: unit,
                items: [
                  for (var i = 0; i < units.length; i++)
                    DropdownMenuItem(value: i, child: Text(units[i])),
                ],
                onChanged: editable
                    ? (value) {
                        if (value == null) return;
                        setState(() {
                          unit = value;
                          notice = null;
                        });
                      }
                    : null,
              ),
            ],
          ),
      ],
    );
  }
}
