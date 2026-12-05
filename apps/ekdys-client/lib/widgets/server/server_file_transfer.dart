import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../settings/settings_row.dart';

Future<void> editServerFileLimit(
  BuildContext context,
  AccountConnection connection,
  ClientStrings s,
) async {
  final session = connection.session;
  try {
    final settings = await connection.manageAdministrator(
      fileTransferPolicy: {'operation': 'read'},
    );
    if (!context.mounted || settings == null || connection.session != session) {
      return;
    }
    final selection = await showDialog<({bool enabled, String bytes})>(
      context: context,
      builder: (_) => _LimitDialog(settings: settings, strings: s),
    );
    if (selection == null ||
        !context.mounted ||
        connection.session != session) {
      return;
    }
    final saved = await connection.manageAdministrator(
      fileTransferPolicy: {
        'operation': 'set',
        'revision': settings['revision'],
        'enabled': selection.enabled,
        'maxBytes': selection.bytes,
      },
    );
    if (context.mounted && saved != null && connection.session == session) {
      showClientSuccess(context, s.operationSaved);
    }
  } catch (error) {
    if (context.mounted && connection.session == session) {
      await showClientError(
        context,
        s,
        error is PlatformException &&
                error.code == 'file_transfer_policy_changed'
            ? s.serverFilePolicyChanged
            : s.operationFailed,
        presentation: ErrorPresentation.timedToast,
      );
    }
  }
}

class _LimitDialog extends StatefulWidget {
  const _LimitDialog({required this.settings, required this.strings});
  final Map<String, Object?> settings;
  final ClientStrings strings;

  @override
  State<_LimitDialog> createState() => _LimitDialogState();
}

class _LimitDialogState extends State<_LimitDialog> {
  static const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB', 'EiB'];
  late final BigInt original;
  late final TextEditingController amount;
  late bool enabled;
  int unit = 0;

  @override
  void initState() {
    super.initState();
    original = BigInt.parse(widget.settings['maxBytes'] as String);
    enabled = widget.settings['enabled'] as bool;
    while (unit + 1 < units.length &&
        original % (BigInt.one << ((unit + 1) * 10)) == BigInt.zero) {
      unit++;
    }
    amount = TextEditingController(text: (original >> (unit * 10)).toString());
  }

  @override
  void dispose() {
    amount.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final n = BigInt.tryParse(amount.text);
    final bytes = n == null || n <= BigInt.zero ? null : n << (unit * 10);
    final valid = bytes != null && bytes.bitLength <= 64;
    return AlertDialog(
      title: Text(s.serverFileLimit),
      content: SizedBox(
        width: 360,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            SettingsSwitchRow(
              switchKey: const ValueKey('server-file-limit-switch'),
              label: s.serverFileLimitSwitch,
              help: s.serverFileLimitHint,
              detail: enabled ? null : Text(s.serverFileUnlimited),
              value: enabled,
              onChanged: (value) => setState(() => enabled = value),
            ),
            if (enabled)
              Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Expanded(
                    child: TextField(
                      controller: amount,
                      keyboardType: TextInputType.number,
                      inputFormatters: [
                        FilteringTextInputFormatter.digitsOnly,
                        LengthLimitingTextInputFormatter(20),
                      ],
                      decoration: InputDecoration(
                        labelText: s.serverFileMaxSize,
                        errorText: valid ? null : s.serverFileSizeInvalid,
                      ),
                      onChanged: (_) => setState(() {}),
                    ),
                  ),
                  const SizedBox(width: 12),
                  DropdownButton<int>(
                    value: unit,
                    items: [
                      for (var i = 0; i < units.length; i++)
                        DropdownMenuItem(value: i, child: Text(units[i])),
                    ],
                    onChanged: (value) {
                      if (value != null) setState(() => unit = value);
                    },
                  ),
                ],
              ),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(s.cancel),
        ),
        FilledButton(
          onPressed: enabled && !valid
              ? null
              : () => Navigator.pop(context, (
                  enabled: enabled,
                  bytes: (valid ? bytes : original).toString(),
                )),
          child: Text(s.save),
        ),
      ],
    );
  }
}
