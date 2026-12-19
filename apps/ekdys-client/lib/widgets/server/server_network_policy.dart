import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/network_policy.dart';
import '../../strings.dart';
import '../client_notice.dart';
import 'server_admin_dialog.dart';

Future<void> editServerNetworkPolicy(
  BuildContext context,
  AccountConnection connection,
  ClientStrings s,
) async {
  final session = connection.session;
  final management = connection.management;
  if (session == null || management == null) return;
  bool current() =>
      identical(connection.management, management) &&
      connection.session == session;
  try {
    final settings = await management.networkPolicy();
    if (!context.mounted || settings == null || !current()) {
      return;
    }
    final saved = await showServerAdminDialog<bool>(
      context,
      connection,
      session,
      NetworkPolicyDialog(
        strings: s,
        settings: settings,
        onRead: () async {
          if (!current()) return null;
          final latest = await management.networkPolicy();
          return current() ? latest : null;
        },
        onSave: (update) async {
          if (!current()) return false;
          final receipt = await management.networkPolicy(update: update);
          return receipt != null && current();
        },
      ),
    );
    if (context.mounted && current() && saved == true) {
      showClientSuccess(context, s.operationSaved);
    }
  } catch (_) {
    if (context.mounted && current()) {
      await showClientError(
        context,
        s,
        s.operationFailed,
        presentation: ErrorPresentation.timedToast,
      );
    }
  }
}

class NetworkPolicyDialog extends StatefulWidget {
  const NetworkPolicyDialog({
    super.key,
    required this.settings,
    required this.strings,
    required this.onRead,
    required this.onSave,
  });
  final ServerNetworkPolicy settings;
  final Future<ServerNetworkPolicy?> Function() onRead;
  final ClientStrings strings;
  final Future<bool> Function(ServerNetworkPolicy update) onSave;
  @override
  State<NetworkPolicyDialog> createState() => _NetworkPolicyDialogState();
}

class _NetworkPolicyDialogState extends State<NetworkPolicyDialog> {
  late ServerNetworkPolicy original = widget.settings;
  final allow = TextEditingController();
  final deny = TextEditingController();
  final totalLimit = TextEditingController();
  final perIpLimit = TextEditingController();
  late bool unlimited;
  int? requestedPerIp;
  bool saving = false;
  String? notice;
  NetworkReview? review;
  ({NetworkRules draft, bool unknown})? pending;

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
    final total = unlimited
        ? null
        : parseServerConnectionLimit(totalLimit.text);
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

  Future<void> _save(NetworkRules rules) async {
    if (saving || pending != null || review != null) return;
    setState(() {
      saving = true;
      notice = null;
    });
    try {
      final saved = await widget.onSave(original.withRules(rules));
      if (!mounted) return;
      if (saved) {
        Navigator.pop(context, true);
      } else {
        notice = widget.strings.operationFailed;
      }
    } catch (error) {
      if (!mounted) return;
      if (error is PlatformException &&
          const {
            'network_policy_changed',
            'network_policy_unknown',
            'account_management_unknown',
          }.contains(error.code)) {
        pending = (
          draft: rules,
          unknown: error.code != 'network_policy_changed',
        );
        await _readCurrent();
      } else {
        notice = widget.strings.operationFailed;
      }
    } finally {
      if (mounted) setState(() => saving = false);
    }
  }

  Future<void> _readCurrent() async {
    final request = pending;
    if (request == null) return;
    final s = widget.strings;
    try {
      final latest = await widget.onRead();
      if (!mounted) return;
      if (latest == null ||
          latest.scope == original.scope &&
              (latest.revision < original.revision ||
                  latest.revision == original.revision &&
                      !latest.rules.matches(original.rules))) {
        notice = s.serverNetworkReadFailed;
        return;
      }
      pending = null;
      if (latest.scope != original.scope) {
        notice = s.serverNetworkScopeChanged;
        _display(latest.rules);
      } else {
        final result = reviewNetworkChanges(
          original.rules,
          request.draft,
          latest.rules,
        );
        review = result.conflicts.isEmpty ? null : result;
        _display(result.current);
        notice = !request.unknown
            ? s.serverNetworkChanged
            : latest.rules.matches(request.draft)
            ? s.serverNetworkVerified
            : s.serverNetworkUnknown;
      }
      original = latest;
    } catch (_) {
      if (mounted) notice = s.serverNetworkReadFailed;
    }
  }

  Future<void> _retryRead() async {
    if (saving || pending == null) return;
    setState(() => saving = true);
    await _readCurrent();
    if (mounted) setState(() => saving = false);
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
    final enabled = !saving && pending == null && review == null;
    final total = unlimited
        ? null
        : parseServerConnectionLimit(totalLimit.text);
    final perIp = parseServerConnectionLimit(perIpLimit.text);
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
      enabled: enabled,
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
          enabled: enabled,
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
              requestedPerIp = parseServerConnectionLimit(text);
            }
            notice = null;
          }),
        );
    return PopScope(
      canPop: !saving,
      child: AlertDialog(
        scrollable: true,
        title: Text(s.serverNetworkPolicy),
        content: SizedBox(
          width: 440,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 12,
            children: [
              Text(s.serverNetworkHint),
              entries(s.serverNetworkAllow, allow, allowed != null),
              entries(s.serverNetworkDeny, deny, denied != null),
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                title: Text(s.serverNetworkUnlimited),
                value: unlimited,
                onChanged: enabled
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
              if (!unlimited)
                limit(s.serverNetworkTotal, totalLimit, validTotal),
              limit(s.serverNetworkPerIp, perIpLimit, validPerIp),
              Text(
                s.serverNetworkScope,
                style: Theme.of(context).textTheme.bodySmall,
              ),
              if (notice case final message?)
                Text(
                  message,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              if (pending?.unknown == true && !saving)
                Text(s.accountManagementUnknown),
              if (pending != null)
                OutlinedButton(
                  onPressed: saving ? null : _retryRead,
                  child: Text(s.serverNetworkRetry),
                ),
              if (review case final conflict?) ...[
                Text(s.serverNetworkConflicts),
                for (final field in conflict.conflicts)
                  Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(switch (field) {
                        NetworkField.allow => s.serverNetworkAllow,
                        NetworkField.deny => s.serverNetworkDeny,
                        NetworkField.limits =>
                          '${s.serverNetworkTotal} / ${s.serverNetworkPerIp}',
                      }, style: Theme.of(context).textTheme.titleSmall),
                      Text(
                        s.serverNetworkCurrentValue(
                          _value(conflict.current, field),
                        ),
                      ),
                      Text(
                        s.serverNetworkDraftValue(
                          _value(conflict.edited, field),
                        ),
                      ),
                    ],
                  ),
                Wrap(
                  spacing: 8,
                  children: [
                    OutlinedButton(
                      onPressed: () => _resolve(conflict.current),
                      child: Text(s.serverNetworkUseCurrent),
                    ),
                    OutlinedButton(
                      onPressed: () => _resolve(conflict.edited),
                      child: Text(s.serverNetworkUseEdits),
                    ),
                  ],
                ),
              ],
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: saving ? null : () => Navigator.pop(context),
            child: Text(s.cancel),
          ),
          FilledButton(
            onPressed:
                !enabled ||
                    !changed ||
                    !validTotal ||
                    !validPerIp ||
                    allowed == null ||
                    denied == null
                ? null
                : () => _save(
                    NetworkRules(
                      allow: allowed,
                      deny: denied,
                      limits: (total: total, perIp: perIp),
                    ),
                  ),
            child: Text(s.save),
          ),
        ],
      ),
    );
  }
}
