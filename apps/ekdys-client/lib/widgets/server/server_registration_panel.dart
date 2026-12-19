import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../navigation/client_page.dart';
import '../../navigation/navigation_badge.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../navigation/navigation_badge.dart';
import '../page_layout.dart';
import '../settings/settings_row.dart';
import 'registration_mail_editor.dart';
import 'registration_mail_sender.dart';
import 'server_admin_dialog.dart';

class RegistrationApprovals extends StatefulWidget {
  const RegistrationApprovals({
    super.key,
    required this.connection,
    required this.strings,
    required this.page,
    required this.onOpen,
  });

  final AccountConnection connection;
  final ClientStrings strings;
  final ClientPage page;
  final ValueChanged<ClientPage> onOpen;

  @override
  State<RegistrationApprovals> createState() => _RegistrationApprovalsState();
}

class _RegistrationApprovalsState extends State<RegistrationApprovals> {
  late final ServerManagement? _management;
  bool? _required;
  bool _loading = false;
  String? _next;
  List<RegistrationApplication>? _applications;

  bool get _current =>
      mounted &&
      _management != null &&
      identical(_management, widget.connection.management);

  @override
  void initState() {
    super.initState();
    _management = widget.connection.management;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!_current) return;
      switch (widget.page) {
        case ClientPage.serverRegistration:
          _run(_policy);
        case ClientPage.registrationApplications:
          _run(_list);
        default:
          break;
      }
    });
  }

  Future<void> _policy({bool? update}) async {
    final required = await _management!.registrationPolicy(update: update);
    if (_current && required != null) setState(() => _required = required);
  }

  Future<void> _list({String? after}) async {
    final page = await _management!.registrationPage(after: after);
    if (!_current || page == null) return;
    setState(() {
      _applications = page.rows;
      _next = page.next;
    });
  }

  Future<void> _decide(String id, bool approved) async {
    String? next;
    await _run(() async {
      final confirmed = await _management!.decideRegistration(
        id,
        approve: approved,
      );
      if (!_current || !confirmed) return;
      final remaining = [
        for (final row in _applications!)
          if (row.id != id) row,
      ];
      if (remaining.isEmpty) next = _next;
      setState(() => _applications = next == null ? remaining : null);
    }, write: true);
    // Paging is a separate read. Leave its cursor available if it fails.
    if (next != null) await _run(() => _list(after: next));
  }

  Future<void> _run(Future<void> Function() work, {bool write = false}) async {
    if (!_current || _loading) return;
    setState(() => _loading = true);
    try {
      await work();
    } on Object catch (error) {
      if (!mounted || !_current) return;
      final s = widget.strings;
      final code = error is PlatformException ? error.code : null;
      final notice = showClientError(
        context,
        s,
        switch (code) {
          'account_management_unknown' when write =>
            s.accountManagementRechecking,
          'registration_request_missing' => s.registrationRequestMissing,
          'account_connection_failed' => s.registrationMailConnectionFailed,
          'account_management_timeout' => s.accountManagementTimeout,
          'registration_approval_busy' => s.registrationMailBusy,
          _ => s.accountManagementFailed,
        },
        presentation: write
            ? ErrorPresentation.dialog
            : ErrorPresentation.timedToast,
      );
      if (!write ||
          (code != 'account_management_unknown' &&
              code != 'registration_request_missing')) {
        unawaited(notice);
        return;
      }
      setState(() {
        _applications = null;
        _required = null;
        _next = null;
      });
      await reloadAdminPanel(
        notice: notice,
        read: widget.page == ClientPage.registrationApplications
            ? _list
            : _policy,
      );
    } finally {
      if (_current) setState(() => _loading = false);
    }
  }

  Future<void> _editMailDomains() async {
    final connection = widget.connection;
    final session = connection.session;
    if (session == null || !_current || _loading) return;
    final s = widget.strings;
    setState(() => _loading = true);
    try {
      final current = await connection.management?.registrationMailDomains();
      if (!mounted || !_current) {
        return;
      }
      if (current == null) {
        throw PlatformException(code: 'registration_approval_busy');
      }
      setState(() => _loading = false);
      var input = current.join('\n');
      final domains = await showServerAdminDialog<List<String>>(
        context,
        connection,
        session,
        Builder(
          builder: (context) => AlertDialog(
            title: Text(s.registrationMailDomains),
            scrollable: true,
            content: SizedBox(
              width: 420,
              child: TextFormField(
                key: const ValueKey('registration-mail-domains-input'),
                initialValue: input,
                minLines: 3,
                maxLines: 8,
                maxLength: 2304,
                autocorrect: false,
                enableSuggestions: false,
                decoration: InputDecoration(
                  labelText: s.registrationMailDomains,
                  hintText: 'qq.com\n163.com\nyeah.net',
                  helperText: s.registrationMailDomainsHelp,
                  helperMaxLines: 3,
                ),
                onChanged: (value) => input = value,
              ),
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context),
                child: Text(s.cancel),
              ),
              FilledButton(
                key: const ValueKey('registration-mail-domains-save'),
                onPressed: () => Navigator.pop(context, [
                  for (final part in input.split(RegExp(r'[\s,，]+')))
                    if (part.isNotEmpty) part,
                ]),
                child: Text(s.save),
              ),
            ],
          ),
        ),
        barrierDismissible: true,
      );
      if (!mounted || !_current || domains == null) {
        return;
      }
      setState(() => _loading = true);
      final receipt = await connection.management?.registrationMailDomains(
        update: domains,
      );
      if (receipt == null && connection.session == session) {
        throw PlatformException(code: 'registration_approval_busy');
      }
      if (mounted && _current) {
        showClientSuccess(context, s.registrationMailDomainsSaved);
      }
    } on Object catch (error) {
      if (mounted && _current) {
        setState(() => _loading = false);
        await showClientError(context, s, switch (error) {
          PlatformException(code: 'registration_mail_domains_invalid') =>
            s.registrationMailDomainsInvalid,
          PlatformException(code: 'registration_approval_busy') =>
            s.registrationMailBusy,
          PlatformException(code: 'account_management_unknown') =>
            s.accountManagementUnknown,
          _ => s.accountManagementFailed,
        });
      }
    } finally {
      if (mounted && _current) {
        setState(() => _loading = false);
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final busy = widget.connection.busy || _loading;
    if (widget.page == ClientPage.registrationMailTemplate) {
      return RegistrationMailEditor(connection: widget.connection, strings: s);
    }
    if (widget.page == ClientPage.registrationApplications) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 12,
        children: [
          if (_loading) const LinearProgressIndicator(),
          if (_applications case final rows?)
            PageSection(
              child: rows.isEmpty
                  ? Text(s.registrationNoRequests)
                  : _approvals(context, s, rows, busy),
            )
          else if (!_loading)
            Align(
              alignment: AlignmentDirectional.centerEnd,
              child: OutlinedButton(
                onPressed: busy ? null : () => _run(() => _list(after: _next)),
                child: Text(s.retryManagement),
              ),
            ),
        ],
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 12,
      children: [
        Card(
          margin: EdgeInsets.zero,
          child: ListTile(
            key: const ValueKey('open-registrationMailTemplate'),
            leading: const Icon(Icons.mail_outline),
            title: Text(s.registrationMailTemplate),
            trailing: const Icon(Icons.chevron_right),
            onTap: busy
                ? null
                : () => widget.onOpen(ClientPage.registrationMailTemplate),
          ),
        ),
        Card(
          margin: EdgeInsets.zero,
          child: ListTile(
            key: const ValueKey('registration-mail-sender'),
            leading: const Icon(Icons.alternate_email),
            title: Text(s.registrationMailSender),
            trailing: const Icon(Icons.chevron_right),
            onTap: busy
                ? null
                : () async {
                    final session = widget.connection.session;
                    if (session == null || !_current) return;
                    final saved = await showServerAdminDialog<bool>(
                      context,
                      widget.connection,
                      session,
                      RegistrationMailSender(
                        connection: widget.connection,
                        strings: s,
                      ),
                    );
                    if (saved == true && context.mounted) {
                      ScaffoldMessenger.maybeOf(context)?.showSnackBar(
                        SnackBar(
                          content: Text(s.registrationMailSenderSaveConfirmed),
                          duration: const Duration(seconds: 3),
                        ),
                      );
                    }
                  },
          ),
        ),
        Card(
          margin: EdgeInsets.zero,
          child: ListTile(
            key: const ValueKey('registration-mail-domains'),
            leading: const Icon(Icons.domain_outlined),
            title: Text(s.registrationMailDomains),
            trailing: const Icon(Icons.chevron_right),
            onTap: busy ? null : _editMailDomains,
          ),
        ),
        if (_loading) const LinearProgressIndicator(),
        Card(
          margin: EdgeInsets.zero,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16),
            child: SettingsSwitchRow(
              switchKey: const ValueKey('registration-approval-switch'),
              icon: Icons.fact_check_outlined,
              label: s.registrationApprovals,
              value: _required ?? false,
              onChanged: busy || _required == null
                  ? null
                  : (value) => _run(() => _policy(update: value), write: true),
            ),
          ),
        ),
        if (_required == null && !_loading)
          Align(
            alignment: AlignmentDirectional.centerEnd,
            child: TextButton(
              onPressed: busy ? null : () => _run(_policy),
              child: Text(s.retryManagement),
            ),
          ),
        Card(
          margin: EdgeInsets.zero,
          child: ListTile(
            key: const ValueKey('open-registrationApplications'),
            leading: const Icon(Icons.list_alt_outlined),
            title: Text(s.registrationApplications),
            trailing: NavigationBadgeIcon(
              badge: NavigationBadge(
                count:
                    (widget.connection.management?.pendingRegistrationCount ??
                    0),
              ),
              child: const Icon(Icons.chevron_right),
            ),
            onTap: busy
                ? null
                : () => widget.onOpen(ClientPage.registrationApplications),
          ),
        ),
      ],
    );
  }

  Widget _approvals(
    BuildContext context,
    ClientStrings s,
    List<RegistrationApplication> rows,
    bool busy,
  ) {
    final local = MaterialLocalizations.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final row in rows)
          ListTile(
            contentPadding: EdgeInsets.zero,
            title: Text(
              row.mailbox,
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
            ),
            subtitle: Text(
              [
                switch (row.platform) {
                  'android' => 'Android',
                  'ios' => 'iOS',
                  'linux' => 'Linux',
                  'macos' => 'macOS',
                  'windows' => 'Windows',
                  _ => s.registrationUnknownDevice,
                },
                '${local.formatShortDate(row.submitted)} ${local.formatTimeOfDay(TimeOfDay.fromDateTime(row.submitted))}',
              ].join(' · '),
            ),
            trailing: Wrap(
              children: [
                for (final approved in [true, false])
                  IconButton(
                    tooltip: approved
                        ? s.registrationApprove
                        : s.registrationReject,
                    icon: Icon(approved ? Icons.check : Icons.close),
                    onPressed: busy ? null : () => _decide(row.id, approved),
                  ),
              ],
            ),
          ),
        if (_next case final next?)
          Align(
            alignment: AlignmentDirectional.centerEnd,
            child: TextButton(
              onPressed: busy ? null : () => _run(() => _list(after: next)),
              child: Text(s.registrationNextPage),
            ),
          ),
      ],
    );
  }
}
