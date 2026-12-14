import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../sha256.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../page_layout.dart';

class ServerNativeUpdatePanel extends StatefulWidget {
  const ServerNativeUpdatePanel({
    super.key,
    required this.account,
    required this.strings,
  });

  final AccountConnection account;
  final ClientStrings strings;

  @override
  State<ServerNativeUpdatePanel> createState() =>
      _ServerNativeUpdatePanelState();
}

class _ServerNativeUpdatePanelState extends State<ServerNativeUpdatePanel> {
  ({String current, String candidate, String version})? _candidate;
  String? _status;

  Future<void> _check() async {
    final s = widget.strings;
    setState(() {
      _candidate = null;
      _status = null;
    });
    try {
      final result = await widget.account.management?.nativeUpdate();
      if (!mounted || result == null) return;
      if (result
          case {
            'state': 'native-update-checked',
            'current': final String current,
            'candidate': final String candidate,
            'version': final String version,
            'updateAvailable': final bool available,
            'recoveryRequired': final bool recovery,
          }
          when isSha256Hex(current) &&
              isSha256Hex(candidate) &&
              (current != candidate) == available &&
              RegExp(r'^(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4})){2}$')
                  .hasMatch(version)) {
        setState(() {
          _status = recovery
              ? s.serverUpdateRecovery
              : available
              ? s.serverUpdateAvailable(version)
              : s.serverUpdateCurrent(version);
          if (available && !recovery) {
            _candidate = (
              current: current,
              candidate: candidate,
              version: version,
            );
          }
        });
        return;
      }
      throw const FormatException('account_response_invalid');
    } on PlatformException catch (error) {
      if (!mounted) return;
      setState(
        () => _status = error.code == 'update_release_asset_missing'
            ? s.serverUpdateUnsigned
            : s.updateStatusFailed,
      );
    } on FormatException {
      if (mounted) setState(() => _status = s.updateStatusFailed);
    }
  }

  Future<void> _apply() async {
    final candidate = _candidate;
    final account = widget.account;
    final owner = account.session;
    final s = widget.strings;
    if (candidate == null) return;
    final accepted = await showClientNotice(
      context,
      kind: NoticeKind.warning,
      title: s.serverUpdateAvailable(candidate.version),
      message: s.serverUpdateConfirm,
      dismissLabel: s.cancel,
      confirmLabel: s.serverUpdateInstall,
    );
    if (!mounted || accepted != true || account.session != owner) return;
    setState(() {
      _candidate = null;
      _status = s.serverUpdateInstalling;
    });
    try {
      final receipt = await account.management?.nativeUpdate(
        selection: (current: candidate.current, candidate: candidate.candidate),
      );
      if (mounted) {
        setState(
          () => _status = receipt == null
              ? s.serverUpdateCheckAgain
              : s.serverUpdateInstalled,
        );
      }
    } on PlatformException catch (error) {
      if (mounted) {
        setState(
          () => _status = error.code == 'account_management_unknown'
              ? s.serverUpdateCheckAgain
              : s.serverUpdateFailed,
        );
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final account = widget.account;
    final running = account.management?.status['state'] != 'stopped';
    return PageSection(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: 10,
        children: [
          Text(
            s.serverNativeUpdate,
            style: Theme.of(context).textTheme.titleMedium,
          ),
          if (_status case final status?) Text(status),
          if (_candidate != null && running) Text(s.serverUpdateStopFirst),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              OutlinedButton(
                onPressed: account.busy ? null : _check,
                child: Text(s.checkUpdates),
              ),
              if (_candidate != null)
                FilledButton(
                  onPressed: running || account.busy ? null : _apply,
                  child: Text(s.serverUpdateInstall),
                ),
            ],
          ),
        ],
      ),
    );
  }
}
