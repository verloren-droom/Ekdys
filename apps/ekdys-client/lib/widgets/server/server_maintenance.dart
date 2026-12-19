import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import 'announcement_editor.dart';
import 'announcement_surface.dart';
import '../client_notice.dart';
import '../page_layout.dart';

typedef OperationDecision = ({Map<String, Object?>? notice});

Future<Map<String, Object?>?> editMaintenanceNotice(
  BuildContext context,
  AccountConnection connection,
  ClientStrings s,
  Map<String, Object?>? initial,
) => Navigator.push<Map<String, Object?>>(
  context,
  MaterialPageRoute(
    builder: (page) => Scaffold(
      appBar: AppBar(title: Text(s.operationAnnouncement)),
      body: PageBody(
        child: AnnouncementEditor(
          connection: connection,
          strings: s,
          busy: false,
          initial: initial,
          maintenance: true,
          onCancel: () => Navigator.pop(page),
          onSubmit: (draft) => Navigator.pop(page, draft),
        ),
      ),
    ),
  ),
);

Future<OperationDecision?> confirmServerOperation(
  BuildContext context,
  AccountConnection account,
  ClientStrings s,
  String title,
  String description, {
  Widget? details,
  bool destructive = false,
}) {
  Map<String, Object?>? draft;
  final enabled = account.management?.status['maintenancePending'] is bool;
  return showDialog<OperationDecision>(
    context: context,
    builder: (dialog) => StatefulBuilder(
      builder: (context, setState) => AlertDialog(
        insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 16),
        actionsPadding: const EdgeInsets.fromLTRB(20, 8, 20, 12),
        title: Text(title),
        scrollable: true,
        content: SizedBox(
          width: 440,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(description),
              if (details != null) ...[const SizedBox(height: 12), details],
              if (draft != null)
                ListTile(
                  contentPadding: EdgeInsets.zero,
                  leading: const Icon(Icons.campaign_outlined),
                  title: Text(draft!['title'] as String),
                  subtitle: Text(
                    draft!['at'] is int
                        ? formatAnnouncementTime(
                            context,
                            DateTime.fromMillisecondsSinceEpoch(
                              draft!['at'] as int,
                            ),
                          )
                        : s.announcementImmediate,
                  ),
                  trailing: IconButton(
                    tooltip: s.noAnnouncement,
                    icon: const Icon(Icons.close),
                    onPressed: () => setState(() => draft = null),
                  ),
                ),
            ],
          ),
        ),
        actionsAlignment: MainAxisAlignment.end,
        actionsOverflowAlignment: OverflowBarAlignment.end,
        actions: [
          if (enabled)
            TextButton.icon(
              onPressed: () async {
                final result = await editMaintenanceNotice(
                  context,
                  account,
                  s,
                  draft,
                );
                if (context.mounted && result != null) {
                  setState(() => draft = result);
                }
              },
              icon: const Icon(Icons.campaign_outlined),
              label: Text(s.operationAnnouncement),
            ),
          TextButton(
            onPressed: () => Navigator.pop(dialog),
            child: Text(s.cancel),
          ),
          FilledButton(
            style: destructive
                ? FilledButton.styleFrom(
                    backgroundColor: Theme.of(context).colorScheme.error,
                    foregroundColor: Theme.of(context).colorScheme.onError,
                  )
                : null,
            onPressed: () => Navigator.pop(dialog, (notice: draft)),
            child: Text(draft == null ? title : s.saveOperation),
          ),
        ],
      ),
    ),
  );
}

String maintenanceError(ClientStrings s, Object error) => switch (error) {
  PlatformException(code: 'maintenance_lifetime') => s.operationLifetime,
  PlatformException(code: 'maintenance_changed' || 'maintenance_rule_in_use') =>
    s.operationChanged,
  PlatformException(code: 'announcement_recipient_unavailable') =>
    s.announcementRecipientUnavailable,
  PlatformException(code: 'announcement_schedule_elapsed') =>
    s.announcementFuture,
  PlatformException(code: 'announcement_capacity') => s.announcementRuleLimit,
  PlatformException(code: 'account_management_unknown') =>
    s.accountManagementUnknown,
  PlatformException(:final code) => '${s.accountManagementFailed} ($code)',
  _ => s.accountManagementFailed,
};

class ServerMaintenancePanel extends StatefulWidget {
  const ServerMaintenancePanel({
    super.key,
    required this.account,
    required this.strings,
  });
  final AccountConnection account;
  final ClientStrings strings;
  @override
  State<ServerMaintenancePanel> createState() => _ServerMaintenancePanelState();
}

class _ServerMaintenancePanelState extends State<ServerMaintenancePanel> {
  Map<String, Object?>? _report;
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _run({'operation': 'list'});
    });
  }

  Future<void> _run(Map<String, Object?> command) async {
    final session = widget.account.session;
    try {
      final response = await widget.account.management?.manageMaintenance(
        command,
      );
      if (mounted && session == widget.account.session) {
        setState(() => _report = response);
        if (response == null) {
          final s = widget.strings;
          await showClientError(
            context,
            s,
            s.operationChanged,
            presentation: command['operation'] == 'list'
                ? ErrorPresentation.timedToast
                : ErrorPresentation.dialog,
          );
        }
      }
    } catch (error) {
      if (mounted && session == widget.account.session) {
        final s = widget.strings;
        await showClientError(
          context,
          s,
          maintenanceError(s, error),
          presentation: command['operation'] == 'list'
              ? ErrorPresentation.timedToast
              : ErrorPresentation.dialog,
        );
      }
    }
  }

  Future<void> _edit(Map plan) async {
    final session = widget.account.session;
    final notice = await editMaintenanceNotice(
      context,
      widget.account,
      widget.strings,
      Map<String, Object?>.from(plan['notice'] as Map),
    );
    if (mounted && widget.account.session == session && notice != null) {
      await _run({
        'operation': 'save',
        'previous': plan['id'],
        'action': plan['action'],
        'generation': plan['generation'],
        'notice': notice,
      });
    }
  }

  Future<void> _cancel(Map plan) async {
    final s = widget.strings, session = widget.account.session;
    final accepted = await showClientNotice(
      context,
      kind: NoticeKind.warning,
      title: s.cancelOperation,
      message: plan['notice']['title'] as String,
      dismissLabel: s.cancel,
      confirmLabel: s.cancelOperation,
    );
    if (mounted && widget.account.session == session && accepted == true) {
      await _run({'operation': 'cancel', 'id': plan['id']});
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings,
        plan = _report?['plan'] as Map?,
        last = _report?['last'] as Map?;
    final busy = widget.account.busy;
    final action = switch (plan?['action']) {
      'restart' => s.restartApplicationService,
      'stop' => s.stopApplicationService,
      'start' => s.startApplicationService,
      _ => s.publishServerPlugin,
    };
    return PageSection(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 12,
        children: [
          Align(
            alignment: AlignmentDirectional.centerEnd,
            child: IconButton(
              tooltip: s.refreshServerStatus,
              icon: const Icon(Icons.refresh),
              onPressed: busy ? null : () => _run({'operation': 'list'}),
            ),
          ),
          if (_report != null && plan == null) Text(s.noOperationPlans),
          if (plan != null) ...[
            Text(action, style: Theme.of(context).textTheme.titleLarge),
            Text(plan['notice']['title'] as String),
            Text(plan['notice']['text'] as String),
            Text(
              formatAnnouncementTime(
                context,
                DateTime.fromMillisecondsSinceEpoch(plan['due'] as int),
              ),
            ),
            Text(
              s.operationDeliveryCount(
                seen: plan['confirmed'] as int,
                total: plan['recipients'] as int,
              ),
            ),
            Wrap(
              spacing: 8,
              children: [
                FilledButton.tonalIcon(
                  onPressed: busy ? null : () => _edit(plan),
                  icon: const Icon(Icons.edit_outlined),
                  label: Text(s.editOperation),
                ),
                OutlinedButton(
                  onPressed: busy ? null : () => _cancel(plan),
                  child: Text(s.cancelOperation),
                ),
              ],
            ),
          ],
          if (last != null)
            Text(
              '${s.operationOutcome} · ${switch (last['state']) {
                'completed' => s.operationFinished,
                'cancelled' => s.operationCancelled,
                'changed' => s.operationChanged,
                _ => s.operationFailed,
              }}',
            ),
        ],
      ),
    );
  }
}
