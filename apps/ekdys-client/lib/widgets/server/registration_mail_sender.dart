import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../help_label.dart';

class RegistrationMailSender extends StatefulWidget {
  const RegistrationMailSender({
    super.key,
    required this.connection,
    required this.strings,
  });

  final AccountConnection connection;
  final ClientStrings strings;

  @override
  State<RegistrationMailSender> createState() => _RegistrationMailSenderState();
}

class _RegistrationMailSenderState extends State<RegistrationMailSender>
    with WidgetsBindingObserver {
  static final _authorizationPattern = RegExp(r'^[!-~]+$');
  final _mailbox = TextEditingController();
  final _authorization = TextEditingController();
  ({int revision, String mailbox, bool oauth, bool configured})? _state;
  bool _reveal = false;
  bool _working = false;
  bool _unavailable = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _run();
    });
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (_reveal && state != AppLifecycleState.resumed) {
      setState(() => _reveal = false);
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _mailbox.dispose();
    _authorization.clear();
    _authorization.dispose();
    super.dispose();
  }

  Future<void> _run({bool save = false}) async {
    if (_working) return;
    final connection = widget.connection;
    final session = connection.session;
    final s = widget.strings;
    setState(() {
      _working = true;
      _reveal = false;
    });
    try {
      final management = connection.management;
      if (management == null) return;
      final state = await management.registrationMailSender(
        update: save
            ? (
                revision: _state!.revision,
                mailbox: _mailbox.text.trim(),
                authorization: _authorization.text,
              )
            : null,
      );
      if (!mounted || connection.session != session) return;
      _authorization.clear();
      if (save) {
        Navigator.pop(context, true);
        return;
      }
      _mailbox.text = state.mailbox;
      setState(() => _state = state);
    } on Object catch (error) {
      if (!mounted || connection.session != session) return;
      final code = error is AccountFailure ? error.code : null;
      if (code == 'registration_mail_sender_unavailable' ||
          code == 'registration_approvals_unavailable') {
        setState(() {
          _unavailable = true;
          _state = null;
        });
        return;
      }
      final unknown =
          code == 'account_management_unknown' ||
          (save &&
              (error is FormatException ||
                  code == 'account_management_failed'));
      final changed = code == 'registration_mail_sender_changed';
      if (unknown || changed) {
        _authorization.clear();
        setState(() => _state = null);
      }
      await showClientError(context, s, switch (code) {
        'registration_mail_sender_unverified' =>
          s.registrationMailSenderUnverified,
        'registration_mail_sender_invalid' => s.registrationMailSenderInvalid,
        'registration_approval_busy' => s.registrationMailBusy,
        'account_connection_failed' => s.registrationMailConnectionFailed,
        _ when changed => s.registrationMailSenderChanged,
        _ when unknown => s.registrationMailSenderUnknown,
        _ => s.managementFailure(error),
      }, title: s.registrationMailSender);
    } finally {
      if (mounted) setState(() => _working = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final state = _state;
    final limit = state?.oauth == true ? 3072 : 256;
    final mailbox = _mailbox.text.trim();
    final authorization = _authorization.text;
    final validMailbox = AccountConnection.validAccountMailbox(mailbox);
    final validAuthorization =
        authorization.length <= limit &&
        _authorizationPattern.hasMatch(authorization);
    final canSave =
        !_working && state != null && validMailbox && validAuthorization;

    return PopScope<bool>(
      canPop: !_working,
      child: AlertDialog(
        title: HelpLabel(
          message: s.registrationMailSenderHelp,
          child: Text(s.registrationMailSender),
        ),
        scrollable: true,
        content: SizedBox(
          width: 400,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            mainAxisSize: MainAxisSize.min,
            spacing: 16,
            children: [
              if (state != null) ...[
                Row(
                  spacing: 8,
                  children: [
                    Icon(
                      state.configured
                          ? Icons.check_circle_outline
                          : Icons.info_outline,
                      color: theme.colorScheme.primary,
                      size: 20,
                    ),
                    Expanded(
                      child: Text(
                        state.configured
                            ? s.registrationMailSenderSaved
                            : s.registrationMailSenderPending,
                        style: theme.textTheme.titleSmall,
                      ),
                    ),
                  ],
                ),
                TextField(
                  controller: _mailbox,
                  decoration: InputDecoration(
                    labelText: s.registrationMailSenderAddress,
                    prefixIcon: const Icon(Icons.alternate_email),
                  ),
                  keyboardType: TextInputType.emailAddress,
                  textInputAction: TextInputAction.next,
                  enabled: !_working,
                  autocorrect: false,
                  enableSuggestions: false,
                  onChanged: (_) => setState(() {}),
                ),
                TextField(
                  controller: _authorization,
                  decoration: InputDecoration(
                    labelText: state.oauth
                        ? s.registrationMailSenderToken
                        : s.registrationMailSenderPassword,
                    prefixIcon: const Icon(Icons.lock_outline),
                    suffixIcon: IconButton(
                      tooltip: _reveal ? s.hideInput : s.showInput,
                      onPressed: _working
                          ? null
                          : () => setState(() => _reveal = !_reveal),
                      icon: Icon(
                        _reveal
                            ? Icons.visibility_off_outlined
                            : Icons.visibility_outlined,
                      ),
                    ),
                  ),
                  obscureText: !_reveal,
                  keyboardType: TextInputType.visiblePassword,
                  smartDashesType: SmartDashesType.disabled,
                  smartQuotesType: SmartQuotesType.disabled,
                  enabled: !_working,
                  enableIMEPersonalizedLearning: false,
                  autocorrect: false,
                  enableSuggestions: false,
                  autofillHints: null,
                  onChanged: (_) => setState(() {}),
                ),
                if (mailbox.isNotEmpty && !validMailbox ||
                    authorization.isNotEmpty && !validAuthorization)
                  Semantics(
                    liveRegion: true,
                    child: Text(
                      s.registrationMailSenderInvalid,
                      style: theme.textTheme.bodySmall?.copyWith(
                        color: theme.colorScheme.error,
                      ),
                    ),
                  ),
              ],
              if (_unavailable) Text(s.registrationMailSenderUnavailable),
              if (_working) const LinearProgressIndicator(),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: _working ? null : () => Navigator.pop(context),
            child: Text(s.close),
          ),
          if (state != null)
            FilledButton(
              onPressed: canSave ? () => _run(save: true) : null,
              child: Text(s.save),
            )
          else if (!_unavailable && !_working)
            FilledButton(
              onPressed: _run,
              child: Text(s.registrationMailReload),
            ),
        ],
      ),
    );
  }
}
