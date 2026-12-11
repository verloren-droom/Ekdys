import '../../navigation/navigation_badge.dart';
import '../navigation/navigation_badge.dart';
import '../client_notice.dart';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../../navigation/client_page.dart';
import '../page_layout.dart';
import '../settings/settings_row.dart';
import 'registration_mail_editor.dart';
import 'registration_mail_sender.dart';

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

typedef _RegistrationApplication = ({
  String id,
  String mailbox,
  String? platform,
  DateTime submitted,
});

class _RegistrationApprovalsState extends State<RegistrationApprovals> {
  bool? _required;
  bool _loading = false;
  bool _loaded = false;
  String? _next;
  List<_RegistrationApplication> _applications = [];
  static final _id = RegExp(r'^[0-9a-f]{32}$');
  static const _platforms = {
    'android',
    'ios',
    'linux',
    'macos',
    'windows',
    'other',
  };

  @override
  void initState() {
    super.initState();
    _scheduleLoad();
  }

  @override
  void didUpdateWidget(RegistrationApprovals oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.page == widget.page) return;
    _applications = [];
    _next = null;
    _loaded = false;
    _loading = false;
    _scheduleLoad();
  }

  void _scheduleLoad() {
    final page = widget.page;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || widget.page != page) return;
      switch (page) {
        case ClientPage.serverRegistration when _required == null:
          _run({'operation': 'get-policy'});
        case ClientPage.registrationApplications:
          _run({'operation': 'list', 'after': null});
        default:
          break;
      }
    });
  }

  Future<void> _run(Map<String, Object?> request) async {
    final connection = widget.connection;
    final session = connection.session;
    final page = widget.page;
    setState(() => _loading = true);
    try {
      final receipt = await connection.manageAdministrator(
        registration: request,
      );
      if (!mounted ||
          receipt == null ||
          connection.session != session ||
          widget.page != page) {
        return;
      }
      switch (receipt['state']) {
        case 'listed':
          final rows = receipt['applications'] as List;
          final next = receipt['next'];
          if (rows.length > 8 ||
              (next != null && (next is! String || !_id.hasMatch(next)))) {
            throw const FormatException('registration_receipt_invalid');
          }
          final applications = [for (final row in rows) _parse(row)];
          setState(() {
            _required = receipt['required'] as bool;
            _loaded = true;
            _applications = applications;
            _next = next as String?;
          });
        case 'configured':
          setState(() => _required = receipt['required'] as bool);
        case 'decided':
          setState(
            () => _applications.removeWhere((row) => row.id == receipt['id']),
          );
          if (_applications.isEmpty && _next != null) {
            await _run({'operation': 'list', 'after': null});
          }
      }
    } on Object catch (error) {
      if (mounted && connection.session == session && widget.page == page) {
        final s = widget.strings;
        await showClientError(
          context,
          s,
          switch (error) {
            PlatformException(code: 'account_management_unknown') =>
              s.accountManagementUnknown,
            PlatformException(code: 'account_connection_failed') =>
              s.registrationMailConnectionFailed,
            PlatformException(code: 'account_management_timeout') =>
              s.accountManagementTimeout,
            PlatformException(code: 'registration_approval_busy') =>
              s.registrationMailBusy,
            _ => s.accountManagementFailed,
          },
          presentation: ['list', 'get-policy'].contains(request['operation'])
              ? ErrorPresentation.timedToast
              : ErrorPresentation.dialog,
        );
      }
    } finally {
      if (mounted &&
          connection.session == session &&
          widget.page == page &&
          _loading) {
        setState(() => _loading = false);
      }
    }
  }

  Future<void> _editMailDomains() async {
    final connection = widget.connection;
    final session = connection.session;
    final page = widget.page;
    final s = widget.strings;
    setState(() => _loading = true);
    try {
      final current = await connection.manageAdministrator(
        registration: {'operation': 'get-mail-domains'},
      );
      if (!mounted || widget.page != page || connection.session != session) {
        return;
      }
      if (current == null) {
        throw PlatformException(code: 'registration_approval_busy');
      }
      setState(() => _loading = false);
      var input = (current['domains'] as List).join('\n');
      final domains = await showDialog<List<String>>(
        context: context,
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
      );
      if (!mounted ||
          widget.page != page ||
          connection.session != session ||
          domains == null) {
        return;
      }
      setState(() => _loading = true);
      final receipt = await connection.manageAdministrator(
        registration: {'operation': 'set-mail-domains', 'domains': domains},
      );
      if (receipt == null && connection.session == session) {
        throw PlatformException(code: 'registration_approval_busy');
      }
      if (mounted && widget.page == page && connection.session == session) {
        showClientSuccess(context, s.registrationMailDomainsSaved);
      }
    } on Object catch (error) {
      if (mounted && widget.page == page && connection.session == session) {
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
      if (mounted && widget.page == page && connection.session == session) {
        setState(() => _loading = false);
      }
    }
  }

  _RegistrationApplication _parse(Object? row) {
    if (row
        case {
          'id': final String id,
          'mailbox': final String mailbox,
          'platform': final String? platform,
          'submitted': final int submitted,
        }
        when _id.hasMatch(id) &&
            mailbox.length <= 254 &&
            mailbox.contains('@') &&
            submitted > 0 &&
            submitted <= 4102444800 &&
            (platform == null || _platforms.contains(platform))) {
      return (
        id: id,
        mailbox: mailbox,
        platform: platform,
        submitted: DateTime.fromMillisecondsSinceEpoch(submitted * 1000),
      );
    }
    throw const FormatException('registration_receipt_invalid');
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final busy = widget.connection.busy;
    if (widget.page == ClientPage.registrationMailTemplate) {
      return RegistrationMailEditor(connection: widget.connection, strings: s);
    }
    if (widget.page == ClientPage.registrationApplications) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 12,
        children: [
          if (_loading) const LinearProgressIndicator(),
          if (_loaded)
            PageSection(
              child: _applications.isEmpty && _next == null
                  ? Text(s.registrationNoRequests)
                  : _approvals(context, s, busy),
            )
          else if (!_loading)
            Align(
              alignment: AlignmentDirectional.centerEnd,
              child: OutlinedButton(
                onPressed: busy
                    ? null
                    : () => _run({'operation': 'list', 'after': null}),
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
                    final saved = await showDialog<bool>(
                      barrierDismissible: false,
                      context: context,
                      builder: (_) => RegistrationMailSender(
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
            onTap: busy || _loading ? null : _editMailDomains,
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
                  : (value) =>
                        _run({'operation': 'require', 'required': value}),
            ),
          ),
        ),
        if (_required == null && !_loading)
          Align(
            alignment: AlignmentDirectional.centerEnd,
            child: TextButton(
              onPressed: busy ? null : () => _run({'operation': 'get-policy'}),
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
                count: widget.connection.pendingRegistrationCount,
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

  Widget _approvals(BuildContext context, ClientStrings s, bool busy) {
    final local = MaterialLocalizations.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final row in _applications)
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
                    onPressed: busy
                        ? null
                        : () => _run({
                            'operation': 'decide',
                            'id': row.id,
                            'approved': approved,
                          }),
                  ),
              ],
            ),
          ),
        if (_next case final next?)
          Align(
            alignment: AlignmentDirectional.centerEnd,
            child: TextButton(
              onPressed: busy
                  ? null
                  : () => _run({'operation': 'list', 'after': next}),
              child: Text(s.registrationNextPage),
            ),
          ),
      ],
    );
  }
}
