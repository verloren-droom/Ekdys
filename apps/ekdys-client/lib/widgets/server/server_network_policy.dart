import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../client_notice.dart';
import 'server_admin_dialog.dart';

Future<void> editServerNetworkPolicy(
  BuildContext context,
  AccountConnection connection,
  ClientStrings s,
) async {
  final session = connection.session;
  try {
    final settings = await connection.manageAdministrator(
      networkPolicy: {'operation': 'read'},
    );
    if (!context.mounted ||
        settings == null ||
        session == null ||
        connection.session != session) {
      return;
    }
    final saved = await showServerAdminDialog<bool>(
      context,
      connection,
      session,
      NetworkPolicyDialog(
        strings: s,
        settings: settings,
        onSave: (rules) async {
          if (connection.session != session) return false;
          final receipt = await connection.manageAdministrator(
            networkPolicy: {
              'operation': 'set',
              'scope': settings['scope'],
              'revision': settings['revision'],
              'rules': rules,
            },
          );
          if (receipt == null || connection.session != session) return false;
          final actual = receipt['rules'] as Map;
          if (receipt['scope'] != settings['scope'] ||
              receipt['revision'] != (settings['revision'] as int) + 1 ||
              actual['maxConnections'] != rules['maxConnections'] ||
              actual['maxPerIp'] != rules['maxPerIp'] ||
              !listEquals(actual['allow'] as List, rules['allow'] as List) ||
              !listEquals(actual['deny'] as List, rules['deny'] as List)) {
            throw PlatformException(code: 'account_management_unknown');
          }
          return true;
        },
      ),
    );
    if (context.mounted && connection.session == session && saved == true) {
      showClientSuccess(context, s.operationSaved);
    }
  } catch (_) {
    if (context.mounted && connection.session == session) {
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
    required this.onSave,
  });
  final Map<String, Object?> settings;
  final ClientStrings strings;
  final Future<bool> Function(Map<String, Object?> rules) onSave;
  @override
  State<NetworkPolicyDialog> createState() => _NetworkPolicyDialogState();
}

class _NetworkPolicyDialogState extends State<NetworkPolicyDialog> {
  late final original = widget.settings['rules'] as Map;
  late final allow = TextEditingController(
    text: (original['allow'] as List).join('\n'),
  );
  late final deny = TextEditingController(
    text: (original['deny'] as List).join('\n'),
  );
  late int? total = original['maxConnections'] as int?;
  late int perIp = original['maxPerIp'] as int;
  bool saving = false, reload = false;
  String? error;

  @override
  void dispose() {
    allow.dispose();
    deny.dispose();
    super.dispose();
  }

  List<String>? networks(String text) {
    final values = <String>{};
    for (final line in text.split('\n')) {
      if (line.trim().isEmpty) continue;
      final ip = canonicalServerNetwork(line.trim());
      if (ip == null || !values.add(ip) || values.length > 32) return null;
    }
    return values.toList();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final allowed = networks(allow.text), denied = networks(deny.text);
    final enabled = !saving && !reload;
    final changed =
        !listEquals(allowed, original['allow'] as List) ||
        !listEquals(denied, original['deny'] as List) ||
        total != original['maxConnections'] ||
        perIp != original['maxPerIp'];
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
      onChanged: (_) => setState(() => error = null),
    );
    Widget limit(
      String label,
      int? value,
      int max,
      ValueChanged<int?> update, {
      bool unlimited = false,
    }) => Row(
      children: [
        Expanded(child: Text(label)),
        DropdownButton<int>(
          key: ValueKey(label),
          hint: unlimited ? Text(s.serverNetworkUnlimited) : null,
          value: value,
          items: [
            if (unlimited)
              DropdownMenuItem(
                value: null,
                child: Text(s.serverNetworkUnlimited),
              ),
            for (var i = 1; i <= max; i++)
              DropdownMenuItem(value: i, child: Text('$i')),
          ],
          onChanged: enabled
              ? (n) {
                  setState(() => update(n));
                }
              : null,
        ),
      ],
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
              limit(s.serverNetworkTotal, total, 8, (value) {
                total = value;
                if (value != null && perIp > value) perIp = value;
              }, unlimited: true),
              limit(s.serverNetworkPerIp, perIp, total ?? 8, (value) {
                if (value != null) perIp = value;
              }),
              Text(
                s.serverNetworkScope,
                style: Theme.of(context).textTheme.bodySmall,
              ),
              if (error != null)
                Text(
                  error!,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: saving ? null : () => Navigator.pop(context),
            child: Text(s.cancel),
          ),
          FilledButton(
            onPressed: !enabled || !changed || allowed == null || denied == null
                ? null
                : () async {
                    setState(() {
                      saving = true;
                      error = null;
                    });
                    var saved = false;
                    try {
                      saved = await widget.onSave({
                        'allow': allowed,
                        'deny': denied,
                        'maxConnections': total,
                        'maxPerIp': perIp,
                      });
                      if (!saved) error = s.operationFailed;
                    } catch (e) {
                      if (e is PlatformException &&
                          (e.code == 'network_policy_changed' ||
                              e.code.contains('unknown'))) {
                        reload = true;
                        error = e.code == 'network_policy_changed'
                            ? s.serverNetworkChanged
                            : s.accountManagementUnknown;
                      } else {
                        error = s.operationFailed;
                      }
                    }
                    if (!context.mounted) return;
                    setState(() => saving = false);
                    if (saved) Navigator.pop(context, true);
                  },
            child: Text(s.save),
          ),
        ],
      ),
    );
  }
}
