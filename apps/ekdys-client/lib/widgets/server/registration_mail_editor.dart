import '../client_notice.dart';

import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/registration_mail_template.dart';
import '../../strings.dart';
import '../page_layout.dart';

class RegistrationMailEditor extends StatefulWidget {
  const RegistrationMailEditor({
    super.key,
    required this.connection,
    required this.strings,
  });

  final AccountConnection connection;
  final ClientStrings strings;

  @override
  State<RegistrationMailEditor> createState() => _RegistrationMailEditorState();
}

class _RegistrationMailEditorState extends State<RegistrationMailEditor> {
  final _subject = TextEditingController();
  final _body = TextEditingController();
  RegistrationMailTemplateState? _saved;
  bool _working = false;
  bool _reloadRequired = false;
  bool _savedNotice = false;

  RegistrationMailTemplate get _draft =>
      (subject: _subject.text, body: _body.text);

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _load();
    });
  }

  @override
  void dispose() {
    _subject.dispose();
    _body.dispose();
    super.dispose();
  }

  void _fill(RegistrationMailTemplate template) {
    _subject.text = template.subject;
    _body.text = template.body;
  }

  Future<void> _load() => _request();

  Future<void> _save(RegistrationMailTemplateState saved) => _request(
    update: (
      revision: saved.revision,
      template: _draft == saved.defaults ? null : _draft,
    ),
  );

  bool _hasChanges(RegistrationMailTemplateState saved) =>
      _draft != saved.active || (saved.custom && _draft == saved.defaults);

  Future<void> _request({
    ({int revision, RegistrationMailTemplate? template})? update,
  }) async {
    final connection = widget.connection;
    final session = connection.session;
    if (session == null || connection.busy || _working) return;
    setState(() {
      _working = true;
      _savedNotice = false;
    });
    try {
      final receipt = await connection.management?.registrationMailTemplate(
        update: update,
      );
      if (!mounted || connection.session != session) return;
      if (receipt == null) {
        throw PlatformException(code: 'registration_approval_busy');
      }
      setState(() {
        _saved = receipt;
        _reloadRequired = false;
        _savedNotice = update != null;
        _fill(receipt.active);
      });
    } on Object catch (error) {
      if (!mounted || connection.session != session) return;
      final s = widget.strings;
      final code = error is PlatformException ? error.code : null;
      setState(() {
        _reloadRequired =
            _reloadRequired ||
            code == 'registration_mail_template_changed' ||
            code == 'account_management_unknown' ||
            (update != null && error is FormatException);
      });
      final message = switch (code) {
        'registration_mail_template_changed' => s.registrationMailChanged,
        'account_management_unknown' => s.registrationMailUnknown,
        'registration_approval_busy' => s.registrationMailBusy,
        _ when update != null && error is FormatException =>
          s.registrationMailUnknown,
        _ => s.accountManagementFailed,
      };
      await showClientError(
        context,
        s,
        message,
        title: s.registrationMailTemplate,
      );
    } finally {
      if (mounted) setState(() => _working = false);
    }
  }

  void _edited(String _) => setState(() => _savedNotice = false);

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final saved = _saved;
    final busy = _working || widget.connection.busy;
    final validSubject = validMailSubject(_subject.text);
    final validBody = validMailBody(_body.text);
    final fields = saved == null
        ? null
        : PageSection(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: 16,
              children: [
                TextField(
                  key: const ValueKey('registration-mail-subject'),
                  controller: _subject,
                  readOnly: busy,
                  inputFormatters: [
                    LengthLimitingTextInputFormatter(maxMailSubjectBytes),
                  ],
                  decoration: InputDecoration(
                    labelText: s.registrationMailSubject,
                    border: const OutlineInputBorder(),
                    counterText:
                        '${utf8.encode(_subject.text).length}/$maxMailSubjectBytes',
                  ),
                  onChanged: _edited,
                ),
                TextField(
                  key: const ValueKey('registration-mail-body'),
                  controller: _body,
                  readOnly: busy,
                  minLines: 5,
                  maxLines: 8,
                  inputFormatters: [
                    LengthLimitingTextInputFormatter(maxMailBodyBytes),
                  ],
                  decoration: InputDecoration(
                    labelText: s.registrationMailBody,
                    alignLabelWithHint: true,
                    helperText: s.registrationMailCodeHint,
                    helperMaxLines: 3,
                    border: const OutlineInputBorder(),
                    counterText:
                        '${utf8.encode(_body.text).length}/$maxMailBodyBytes',
                  ),
                  onChanged: _edited,
                ),
                Wrap(
                  alignment: WrapAlignment.end,
                  spacing: 8,
                  runSpacing: 8,
                  children: [
                    TextButton(
                      onPressed:
                          busy || _reloadRequired || _draft == saved.defaults
                          ? null
                          : () => setState(() {
                              _savedNotice = false;
                              _fill(saved.defaults);
                            }),
                      child: Text(s.registrationMailRestore),
                    ),
                    FilledButton(
                      onPressed: busy || _reloadRequired || !_hasChanges(saved)
                          ? null
                          : () async {
                              if (!validSubject || !validBody) {
                                await showClientError(
                                  context,
                                  s,
                                  [
                                    if (!validSubject)
                                      s.registrationMailSubjectInvalid,
                                    if (!validBody)
                                      s.registrationMailBodyInvalid,
                                  ].join('\n'),
                                  title: s.registrationMailTemplate,
                                );
                                return;
                              }
                              await _save(saved);
                            },
                      child: Text(s.save),
                    ),
                  ],
                ),
              ],
            ),
          );
    final preview = saved == null
        ? null
        : PageSection(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: 12,
              children: [
                Text(
                  s.registrationMailPreview,
                  style: theme.textTheme.labelLarge,
                ),
                if (validSubject)
                  Text(_subject.text, style: theme.textTheme.titleMedium),
                if (validBody) ...[
                  const Divider(height: 1),
                  Text(
                    _body.text.replaceFirst(registrationMailCode, '12345678'),
                  ),
                ],
              ],
            ),
          );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 12,
      children: [
        if (busy && saved == null) const LinearProgressIndicator(),
        if ((_reloadRequired || saved == null) && !busy)
          Align(
            alignment: AlignmentDirectional.centerStart,
            child: TextButton.icon(
              onPressed: _load,
              icon: const Icon(Icons.refresh),
              label: Text(s.registrationMailReload),
            ),
          ),
        if (_savedNotice)
          Semantics(liveRegion: true, child: Text(s.registrationMailSaved)),
        if (fields != null && preview != null)
          LayoutBuilder(
            builder: (context, bounds) =>
                bounds.maxWidth >=
                    720 * MediaQuery.textScalerOf(context).scale(1)
                ? Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    spacing: 12,
                    children: [
                      Expanded(child: fields),
                      Expanded(child: preview),
                    ],
                  )
                : Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    spacing: 12,
                    children: [fields, preview],
                  ),
          ),
      ],
    );
  }
}
