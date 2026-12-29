import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/network_policy.dart';
import '../../bridge/server_limits.dart';
import '../../strings.dart';
import 'server_policy_editor.dart';

Future<void> editServerNetworkPolicy(
  BuildContext context,
  AccountConnection connection,
  ClientStrings s,
) => editServerPolicy<ServerNetworkPolicy>(
  context,
  connection,
  s,
  request: (management, update) => management.networkPolicy(update: update),
  editor: _NetworkDialog.new,
  savedMessage: s.operationSaved,
);

class _NetworkDialog extends ServerPolicyDialog<ServerNetworkPolicy> {
  const _NetworkDialog(super.strings, super.settings, super.send)
    : super(
        changedCode: 'network_policy_changed',
        unknownCode: 'network_policy_unknown',
      );

  @override
  ServerPolicyEditor<ServerNetworkPolicy> createState() => _NetworkEditor();
}

class _NetworkEditor extends ServerPolicyEditor<ServerNetworkPolicy> {
  final allow = TextEditingController();
  final deny = TextEditingController();
  final totalLimit = TextEditingController();
  final perIpLimit = TextEditingController();
  late bool unlimited;
  int? requestedPerIp;
  NetworkReview? review;
  @override
  bool get hasConflicts => review != null;

  @override
  void initState() {
    super.initState();
    _display(original.rules);
  }

  void _display(NetworkRules rules) {
    allow.text = rules.allow.join('\n');
    deny.text = rules.deny.join('\n');
    unlimited = rules.limits.total == null;
    totalLimit.text = rules.limits.total?.toString() ?? '';
    requestedPerIp = rules.limits.perIp;
    perIpLimit.text = rules.limits.perIp.toString();
  }

  void _adjustLimits() {
    final perIp = requestedPerIp;
    if (perIp == null) return;
    final total = unlimited ? null : parseServerLimit(totalLimit.text);
    // A partial total like "1" while typing "128" must not erase the intended cap.
    final effective = total != null && total < perIp ? total : perIp;
    if (perIpLimit.text != '$effective') perIpLimit.text = '$effective';
  }

  @override
  void dispose() {
    allow.dispose();
    deny.dispose();
    totalLimit.dispose();
    perIpLimit.dispose();
    super.dispose();
  }

  @override
  String? reconcile(
    ServerNetworkPolicy latest,
    ServerNetworkPolicy draft, {
    required bool unknown,
  }) {
    final s = widget.strings;
    if (latest.scope != original.scope) {
      _display(latest.rules);
      return s.serverNetworkScopeChanged;
    }
    if (latest.revision < original.revision ||
        latest.revision == original.revision &&
            !latest.rules.matches(original.rules)) {
      return null;
    }
    final result = reviewNetworkChanges(
      original.rules,
      draft.rules,
      latest.rules,
    );
    review = result.conflicts.isEmpty ? null : result;
    _display(result.current);
    if (!unknown) return s.serverNetworkChanged;
    return latest.rules.matches(draft.rules)
        ? s.serverNetworkVerified
        : s.serverNetworkUnknown;
  }

  void _resolve(NetworkRules rules) => setState(() {
    review = null;
    _display(rules);
  });

  String _value(NetworkRules rules, NetworkField field) {
    final s = widget.strings;
    if (field == NetworkField.limits) {
      final limits = rules.limits;
      return '${limits.total ?? s.serverNetworkUnlimited} / ${limits.perIp}';
    }
    final entries = field == NetworkField.allow ? rules.allow : rules.deny;
    return entries.isEmpty ? s.serverNetworkEmpty : entries.join(', ');
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final allowed = parseNetworkList(allow.text),
        denied = parseNetworkList(deny.text);
    final total = unlimited ? null : parseServerLimit(totalLimit.text);
    final perIp = parseServerLimit(perIpLimit.text);
    final validTotal = unlimited || total != null;
    final validPerIp = perIp != null && (total == null || perIp <= total);
    final changed =
        !listEquals(allowed, original.rules.allow) ||
        !listEquals(denied, original.rules.deny) ||
        total != original.rules.limits.total ||
        perIp != original.rules.limits.perIp;
    Widget entries(
      String label,
      TextEditingController controller,
      bool valid,
    ) => TextField(
      controller: controller,
      minLines: 2,
      maxLines: 4,
      enabled: editable,
      autocorrect: false,
      enableSuggestions: false,
      keyboardType: TextInputType.multiline,
      inputFormatters: [LengthLimitingTextInputFormatter(1024)],
      decoration: InputDecoration(
        labelText: label,
        border: const OutlineInputBorder(),
        errorText: valid ? null : s.serverNetworkInvalid,
      ),
      onChanged: (_) => setState(() => notice = null),
    );
    Widget limit(String label, TextEditingController controller, bool valid) =>
        TextField(
          key: ValueKey(label),
          controller: controller,
          enabled: editable,
          keyboardType: TextInputType.number,
          autocorrect: false,
          enableSuggestions: false,
          decoration: InputDecoration(
            labelText: label,
            border: const OutlineInputBorder(),
            errorText: valid ? null : s.serverNetworkLimitInvalid,
            errorMaxLines: 3,
          ),
          onChanged: (text) => setState(() {
            if (controller == totalLimit) {
              _adjustLimits();
            } else {
              requestedPerIp = parseServerLimit(text);
            }
            notice = null;
          }),
        );
    return dialog(
      title: s.serverNetworkPolicy,
      hint: s.serverNetworkHint,
      width: 440,
      update:
          !changed ||
              !validTotal ||
              !validPerIp ||
              allowed == null ||
              denied == null
          ? null
          : () => original.withRules(
              NetworkRules(
                allow: allowed,
                deny: denied,
                limits: (total: total, perIp: perIp),
              ),
            ),
      fields: [
        if (review case final conflict?)
          ServerPolicyConflicts(
            strings: s,
            fields: [
              for (final field in conflict.conflicts)
                (
                  label: switch (field) {
                    NetworkField.allow => s.serverNetworkAllow,
                    NetworkField.deny => s.serverNetworkDeny,
                    NetworkField.limits =>
                      '${s.serverNetworkTotal} / ${s.serverNetworkPerIp}',
                  },
                  current: _value(conflict.current, field),
                  edited: _value(conflict.edited, field),
                ),
            ],
            useCurrent: () => _resolve(conflict.current),
            useEdits: () => _resolve(conflict.edited),
          ),
        entries(s.serverNetworkAllow, allow, allowed != null),
        entries(s.serverNetworkDeny, deny, denied != null),
        CheckboxListTile(
          contentPadding: EdgeInsets.zero,
          title: Text(s.serverNetworkUnlimited),
          value: unlimited,
          onChanged: editable
              ? (value) => setState(() {
                  unlimited = value!;
                  if (!unlimited && totalLimit.text.isEmpty) {
                    totalLimit.text = perIpLimit.text;
                  }
                  _adjustLimits();
                  notice = null;
                })
              : null,
        ),
        if (!unlimited) limit(s.serverNetworkTotal, totalLimit, validTotal),
        limit(s.serverNetworkPerIp, perIpLimit, validPerIp),
        Text(
          s.serverNetworkScope,
          style: Theme.of(context).textTheme.bodySmall,
        ),
      ],
    );
  }
}
