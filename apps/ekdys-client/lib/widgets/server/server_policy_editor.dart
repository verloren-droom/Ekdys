import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../help_label.dart';
import 'server_admin_dialog.dart';

typedef PolicyRequest<T> = Future<T?> Function([T? update]);

/// Keep all reads, edits and recovery reads bound to the same administrator.
Future<void> editServerPolicy<T extends Object>(
  BuildContext context,
  AccountConnection connection,
  ClientStrings s, {
  required Future<T?> Function(ServerManagement management, T? update) request,
  required ServerPolicyDialog<T> Function(ClientStrings, T, PolicyRequest<T>)
  editor,
  required String savedMessage,
}) async {
  final session = connection.session;
  final management = connection.management;
  if (session == null || management == null) return;
  bool current() =>
      identical(connection.management, management) &&
      connection.session == session;
  Future<T?> send([T? update]) async {
    if (!current()) return null;
    final receipt = await request(management, update);
    return current() ? receipt : null;
  }

  try {
    final settings = await send();
    if (!context.mounted || settings == null || !current()) return;
    final saved = await showServerAdminDialog<bool>(
      context,
      connection,
      session,
      editor(s, settings, send),
    );
    if (context.mounted && current() && saved == true) {
      showClientSuccess(context, savedMessage);
    }
  } on Exception catch (error) {
    if (context.mounted && current()) {
      await showClientError(
        context,
        s,
        s.managementFailure(error, fallback: s.operationFailed),
        presentation: ErrorPresentation.timedToast,
      );
    }
  }
}

abstract class ServerPolicyDialog<T extends Object> extends StatefulWidget {
  const ServerPolicyDialog(
    this.strings,
    this.settings,
    this.send, {
    super.key,
    required this.changedCode,
    this.unknownCode,
  });

  final ClientStrings strings;
  final T settings;
  final PolicyRequest<T> send;
  final String changedCode;
  final String? unknownCode;
}

/// A pending write permits only a read. Each policy owns its validity and
/// field merge rules, including what constitutes a conflict.
abstract class ServerPolicyEditor<T extends Object>
    extends State<ServerPolicyDialog<T>> {
  late T original = widget.settings;
  final _feedback = GlobalKey();
  ({T draft, bool unknown})? _pending;
  bool _saving = false;
  String? notice;
  bool get hasConflicts;
  bool get editable => !_saving && _pending == null && !hasConflicts;

  /// Return null for stale or inconsistent reads, leaving the draft pending.
  String? reconcile(T latest, T draft, {required bool unknown});

  Future<void> _save(T draft) async {
    if (!editable) return;
    setState(() {
      _saving = true;
      notice = null;
    });
    try {
      final receipt = await widget.send(draft);
      if (!mounted) return;
      if (receipt != null) {
        Navigator.pop(context, true);
      } else {
        notice = widget.strings.operationFailed;
      }
    } on AccountFailure catch (error) {
      if (!mounted) return;
      final unknown =
          error.code == widget.unknownCode ||
          error.code == 'account_management_unknown';
      if (unknown || error.code == widget.changedCode) {
        _pending = (draft: draft, unknown: unknown);
        await _readCurrent();
      } else {
        final s = widget.strings;
        notice = s.managementFailure(error, fallback: s.operationFailed);
      }
    } on FormatException {
      if (mounted) notice = widget.strings.operationFailed;
    } finally {
      _finish();
    }
  }

  Future<void> _readCurrent() async {
    final request = _pending;
    if (request == null) return;
    T? latest;
    try {
      latest = await widget.send();
    } on AccountFailure catch (error) {
      // Keep the draft locked until the administrator can verify the server.
      if (error.retryAfter != null) {
        notice = widget.strings.managementFailure(error);
        return;
      }
    } on FormatException {
      // An invalid receipt cannot confirm or discard a write.
    }
    if (!mounted) return;
    final response = latest == null
        ? null
        : reconcile(latest, request.draft, unknown: request.unknown);
    if (latest != null && response != null) {
      original = latest;
      _pending = null;
    }
    notice = response ?? widget.strings.serverNetworkReadFailed;
  }

  Future<void> _retryRead() async {
    if (_saving || _pending == null) return;
    setState(() => _saving = true);
    try {
      await _readCurrent();
    } finally {
      _finish();
    }
  }

  void _finish() {
    if (!mounted) return;
    setState(() => _saving = false);
    if (notice == null) return;
    // A keyboard or a long form can leave the recovery action off screen.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final target = _feedback.currentContext;
      if (target != null && ModalRoute.of(target)?.isCurrent == true) {
        unawaited(Scrollable.ensureVisible(target));
      }
    });
  }

  Widget dialog({
    required String scope,
    required String title,
    required String hint,
    required double width,
    required List<Widget> fields,
    required T Function()? update,
  }) {
    final s = widget.strings;
    return PopScope(
      canPop: !_saving,
      child: AlertDialog(
        scrollable: true,
        insetPadding: const EdgeInsets.all(16),
        title: HelpLabel(message: hint, child: Text(title)),
        content: SizedBox(
          width: width,
          // Retire input method sessions and undo history on a directory change.
          child: Column(
            key: ValueKey(scope),
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 12,
            children: [
              if (_saving) const LinearProgressIndicator(),
              if (notice case final message?)
                Semantics(
                  key: _feedback,
                  liveRegion: true,
                  child: Text(message),
                ),
              if (_pending?.unknown == true && !_saving)
                Text(s.accountManagementUnknown),
              if (_pending != null)
                OutlinedButton(
                  onPressed: _saving ? null : _retryRead,
                  child: Text(s.serverNetworkRetry),
                ),
              ...fields,
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: _saving ? null : () => Navigator.pop(context),
            child: Text(s.cancel),
          ),
          FilledButton(
            onPressed: editable && update != null
                ? () => _save(update())
                : null,
            child: Text(s.save),
          ),
        ],
      ),
    );
  }
}

class ServerPolicyConflicts extends StatelessWidget {
  const ServerPolicyConflicts({
    super.key,
    required this.strings,
    required this.fields,
    required this.useCurrent,
    required this.useEdits,
  });

  final ClientStrings strings;
  final List<({String label, String current, String edited})> fields;
  final VoidCallback useCurrent;
  final VoidCallback useEdits;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.start,
    spacing: 12,
    children: [
      for (final field in fields)
        Wrap(
          spacing: 12,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            Text(field.label, style: Theme.of(context).textTheme.titleSmall),
            Text(strings.serverNetworkCurrentValue(field.current)),
            Text(strings.serverNetworkDraftValue(field.edited)),
          ],
        ),
      Wrap(
        spacing: 8,
        children: [
          OutlinedButton(
            onPressed: useCurrent,
            child: Text(strings.serverNetworkUseCurrent),
          ),
          OutlinedButton(
            onPressed: useEdits,
            child: Text(strings.serverNetworkUseEdits),
          ),
        ],
      ),
    ],
  );
}
