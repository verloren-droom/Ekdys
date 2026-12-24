import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/services.dart' show LengthLimitingTextInputFormatter;
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/network_policy.dart';
import '../../platform/file_export.dart';
import '../../navigation/navigation_badge.dart';
import '../../platform/selected_file.dart';
import '../../strings.dart';
import '../brand_logo.dart';
import '../client_notice.dart';
import '../file_drop_target.dart';
import '../navigation/navigation_badge.dart';
import '../settings/settings_action_button.dart';

Future<Uint8List?> _selectProfile(bool Function() current) =>
    pickServerProfileFile(
      limit: AccountConnection.maxProfileBytes,
      current: current,
    );

Future<bool?> showServerSetup(
  BuildContext context,
  AccountConnection account,
  ClientStrings strings, {
  VoidCallback? onRegistrationApplications,
}) => showDialog<bool>(
  context: context,
  builder: (_) => ServerSetupDialog(
    connection: account,
    strings: strings,
    onRegistrationApplications: onRegistrationApplications,
  ),
);

Future<bool?> showAccountProfileImport(
  BuildContext context,
  AccountConnection account,
  ClientStrings strings,
) => showDialog<bool>(
  context: context,
  builder: (context) => AlertDialog(
    title: Text(strings.signIn),
    content: Text(strings.accountUpgradeImportHint),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: Text(strings.close),
      ),
      ServerProfileImportButton(
        key: const ValueKey('account-profile-import'),
        connection: account,
        strings: strings,
        requireAccount: true,
        onSaved: () => Navigator.pop(context, true),
      ),
    ],
  ),
);

Future<AccountSwitchTarget?> showAccountSwitchProfile(
  BuildContext context,
  AccountConnection account,
  ClientStrings strings,
) => showDialog<AccountSwitchTarget>(
  context: context,
  builder: (dialog) => AlertDialog(
    title: Text(strings.importServerForAccount),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(dialog),
        child: Text(strings.cancel),
      ),
      ServerProfileImportButton(
        connection: account,
        strings: strings,
        onPrepared: (target) => Navigator.pop(dialog, target),
      ),
    ],
  ),
);

String _serverError(ClientStrings s, Object error, String fallback) {
  final code = switch (error) {
    AccountFailure(:final code) => code,
    FormatException(:final message) => message,
    _ => null,
  };
  return switch (code) {
    'server_runtime_unavailable' => s.serverRuntimeUnavailable,
    'server_profile_response_invalid' => fallback,
    'server_profile_replaced_close_failed' => s.serverReplacedCloseFailed,
    'server_profile_store_failed' => s.serverProfileStoreFailed,
    'account_profile_required' => s.accountProfileRequired,
    'server_origin_invalid' ||
    'server_origin_mismatch' ||
    'server_address_invalid' ||
    'server_roots_invalid' ||
    'server_revocation_invalid' ||
    'server_reference_invalid' ||
    'server_request_invalid' ||
    'server_profile_invalid' => s.serverCredentialInvalid,
    _ => error is FormatException ? s.serverCredentialInvalid : fallback,
  };
}

class ServerProfileImportButton extends StatefulWidget {
  const ServerProfileImportButton({
    super.key,
    required this.connection,
    required this.strings,
    this.selectProfile = _selectProfile,
    this.requireAccount = false,
    this.onSaved,
    this.onPrepared,
    this.compact = false,
  });

  final AccountConnection connection;
  final ClientStrings strings;
  final Future<Uint8List?> Function(bool Function() current) selectProfile;
  final bool requireAccount;
  final VoidCallback? onSaved;
  final ValueChanged<AccountSwitchTarget>? onPrepared;
  final bool compact;

  @override
  State<ServerProfileImportButton> createState() =>
      _ServerProfileImportButtonState();
}

class _ServerProfileImportButtonState extends State<ServerProfileImportButton> {
  bool _selecting = false;

  Future<void> _import(
    Future<Uint8List?> Function(bool Function() current) select,
  ) async {
    if (_selecting || !_canImport) return;
    final connection = widget.connection;
    final active = connection.watchServerProfile();
    bool visible() =>
        connection == widget.connection &&
        ModalRoute.of(context)?.isCurrent != false;
    bool current() => mounted && visible() && active();
    setState(() => _selecting = true);
    Uint8List? bytes;
    try {
      bytes = await select(current);
      if (bytes == null || !current() || !_canImport) return;
      if (widget.onPrepared case final prepared?) {
        final target = await connection.prepareServerSwitch(
          bytes,
          confirm: _confirm,
        );
        if (target != null && current()) {
          prepared(target);
        }
        return;
      }
      final saved = await connection.saveServer(
        null,
        bytes,
        requireAccount: widget.requireAccount,
        confirm: _confirm,
      );
      if (saved && mounted && visible()) {
        if (widget.onSaved case final continueSignIn?) {
          continueSignIn();
        } else {
          showClientSuccess(
            context,
            widget.strings.serverStatusLabel(ServerStatus.saved),
          );
        }
      }
    } catch (error) {
      // Saving can replace this profile. Only a pending picker still needs
      // the original profile to report its failure.
      if (!mounted || !visible() || (bytes == null && !active())) return;
      final s = widget.strings;
      await showClientError(
        context,
        s,
        _serverError(s, error, s.serverImportFailed),
        title: s.serverImport,
      );
    } finally {
      bytes?.fillRange(0, bytes.length, 0);
      if (mounted) setState(() => _selecting = false);
    }
  }

  bool get _canImport =>
      widget.connection.canCheck &&
      (widget.onPrepared == null || widget.connection.session != null);

  Future<bool> _confirm(ServerImportPreview preview) async {
    if (!mounted || ModalRoute.of(context)?.isCurrent == false) return false;
    final s = widget.strings;
    return await showDialog<bool>(
          context: context,
          builder: (context) => AlertDialog(
            title: Text(s.serverConfiguration),
            scrollable: true,
            insetPadding: const EdgeInsets.symmetric(
              horizontal: 16,
              vertical: 24,
            ),
            content: SizedBox(
              width: 440,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                spacing: 8,
                children: [
                  SelectableText(
                    preview.origin,
                    key: const ValueKey('server-selected-address'),
                  ),
                  if (preview.disconnectsAccount) Text(s.replaceServerSession),
                  if (preview.certificate case final fingerprint?) ...[
                    Text(
                      s.serverCertificateDigest,
                      style: Theme.of(context).textTheme.titleSmall,
                    ),
                    _Fingerprint(value: fingerprint),
                    Text(
                      s.serverFingerprintCheck,
                      style: Theme.of(context).textTheme.bodySmall,
                    ),
                  ],
                ],
              ),
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context),
                child: Text(s.cancel),
              ),
              FilledButton(
                key: const ValueKey('server-confirm-import'),
                onPressed: () => Navigator.pop(context, true),
                child: Text(widget.requireAccount ? s.continueAction : s.save),
              ),
            ],
          ),
        ) ==
        true;
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([
      widget.connection,
      widget.connection.runtime,
    ]),
    builder: (context, _) {
      final enabled = !_selecting && _canImport;
      void select() => _import(widget.selectProfile);
      return FileDropTarget(
        kind: FileDropKind.serverProfile,
        enabled: enabled,
        onDropped: (files, _) => _import((_) async {
          if (files case {'file': final Uint8List bytes}
              when files.length == 1) {
            return bytes;
          }
          throw const FormatException('server_profile_drop_invalid');
        }),
        onPathDropped: (path, directory) => _import((current) async {
          if (directory) {
            throw const FormatException('server_profile_drop_invalid');
          }
          return readSelectedPath(
            path,
            limit: AccountConnection.maxProfileBytes,
            error: 'server_profile_size',
            current: current,
          );
        }),
        child: SettingsActionButton(
          label: widget.strings.serverImport,
          tooltip: _selecting ? widget.strings.serverImporting : null,
          icon: _selecting
              ? Icon(
                  Icons.hourglass_top_rounded,
                  size: 18,
                  semanticLabel: widget.strings.serverImporting,
                )
              : const Icon(Icons.file_open_outlined, size: 18),
          onPressed: enabled ? select : null,
          compact: widget.compact,
        ),
      );
    },
  );
}

class _Fingerprint extends StatelessWidget {
  const _Fingerprint({required this.value});

  final String value;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: theme.colorScheme.surfaceContainerHighest,
        borderRadius: BorderRadius.circular(12),
      ),
      child: SelectableText(
        value,
        style: theme.textTheme.bodyMedium?.copyWith(
          fontFamily: 'monospace',
          letterSpacing: 0,
        ),
      ),
    );
  }
}

class ServerSetupDialog extends StatefulWidget {
  const ServerSetupDialog({
    super.key,
    required this.connection,
    required this.strings,
    this.onRegistrationApplications,
  });

  final AccountConnection connection;
  final ClientStrings strings;
  final VoidCallback? onRegistrationApplications;

  @override
  State<ServerSetupDialog> createState() => _ServerSetupDialogState();
}

class _ServerSetupDialogState extends State<ServerSetupDialog> {
  late final Listenable _changes = Listenable.merge([
    connection,
    connection.runtime,
  ]);
  var _manualForm = GlobalKey<_ServerProfileFieldsState>();
  late var _initial = connection.publicServerFields;
  bool _edited = false;
  bool _details = false;
  bool _submitting = false;
  bool _cleared = false;

  AccountConnection get connection => widget.connection;
  ClientStrings get s => widget.strings;

  Future<void> _run(
    Future<void> Function() submit, {
    String? failureMessage,
  }) async {
    if (_submitting || connection.busy) return;
    setState(() => _submitting = true);
    try {
      await submit();
    } catch (error) {
      if (mounted &&
          (error is! AccountFailure || error.code != 'gui_request_cancelled')) {
        await showClientError(
          context,
          s,
          _serverError(s, error, failureMessage ?? s.serverCheckFailed),
          title: s.serverConfiguration,
        );
      }
    } finally {
      if (mounted) setState(() => _submitting = false);
    }
  }

  Future<void> _save() async {
    final editor = _manualForm.currentState;
    if (editor == null) return;
    final profile = editor.read();
    if (profile == null) {
      await showClientError(
        context,
        s,
        [s.serverFieldRequired, ...editor.missingFields].join('\n'),
        title: s.serverConfiguration,
      );
      return;
    }
    await _run(() async {
      final saved = await connection.saveServer(profile.origin, profile.bytes);
      if (saved && mounted && ModalRoute.of(context)?.isCurrent == true) {
        showClientSuccess(context, s.serverStatusLabel(ServerStatus.saved));
        Navigator.of(context).pop(true);
      }
    });
  }

  Future<void> _clear() => _run(() async {
    await connection.forget();
    if (!mounted || connection.canForget) return;
    _initial = const {};
    _manualForm = GlobalKey<_ServerProfileFieldsState>();
    _edited = false;
    _details = false;
    _cleared = true;
  });

  Future<void> _exportLoginProfile() => _run(() async {
    final owner = connection;
    final active = owner.watchServerProfile();
    bool current() =>
        mounted &&
        owner == connection &&
        active() &&
        ModalRoute.of(context)?.isCurrent == true;
    final saved = await saveSelectedFile(
      'server-login.json',
      read: () async => owner.exportServerLoginProfile(),
      current: current,
      limit: AccountConnection.maxProfileBytes,
      error: 'server_profile_size',
    );
    if (mounted && current() && saved) {
      showClientSuccess(context, s.serverLoginProfileExported);
    }
  }, failureMessage: s.serverLoginProfileExportFailed);

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: _changes,
    builder: (context, _) {
      final busy = _submitting || connection.busy;
      final signedIn = connection.id != null;
      final canVerify = !_edited && connection.canVerifyProfile;
      final compact =
          MediaQuery.sizeOf(context).width <
          440 * MediaQuery.textScalerOf(context).scale(1);
      final cleared = _cleared && !_edited && connection.origin == null;
      final status = !connection.serverAvailable
          ? s.serverRuntimeUnavailable
          : cleared
          ? s.serverProfileCleared
          : canVerify || connection.profileStatus == ServerStatus.restoreFailed
          ? s.serverStatusLabel(connection.profileStatus)
          : null;
      return PopScope(
        canPop: !busy,
        child: AlertDialog(
          title: Text(s.serverConfiguration),
          scrollable: true,
          insetPadding: EdgeInsets.symmetric(
            horizontal: compact ? 16 : 40,
            vertical: 24,
          ),
          actionsPadding: const EdgeInsets.fromLTRB(24, 8, 24, 16),
          content: SizedBox(
            width: 440,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              spacing: 12,
              children: [
                if (status != null)
                  Semantics(
                    liveRegion: true,
                    child: _ConnectionStatus(
                      status: connection.profileStatus,
                      available: connection.serverAvailable,
                      cleared: cleared,
                      label: status,
                    ),
                  ),
                if (widget.onRegistrationApplications case final open?
                    when (connection.management?.pendingRegistrationCount ??
                            0) >
                        0)
                  ListTile(
                    key: const ValueKey('server-settings-registrations'),
                    contentPadding: EdgeInsets.zero,
                    leading: const Icon(Icons.how_to_reg_outlined),
                    title: Text(s.registrationApplications),
                    trailing: NavigationBadgeLabel(
                      badge: NavigationBadge(
                        count:
                            (connection.management?.pendingRegistrationCount ??
                            0),
                      ),
                    ),
                    onTap: busy
                        ? null
                        : () {
                            Navigator.of(context).pop();
                            open();
                          },
                  ),
                if (connection.serverOrigin case final origin?)
                  _SavedServerFields(
                    displayOrigin: origin,
                    strings: s,
                    details: _details,
                    onToggleDetails: busy || _edited
                        ? null
                        : () => setState(() => _details = !_details),
                  ),
                if (connection.serverOrigin == null || _details)
                  _ServerProfileFields(
                    key: _manualForm,
                    strings: s,
                    initial: connection.serverOrigin == null
                        ? _initial
                        : connection.publicServerFields,
                    showOrigin:
                        connection.serverOrigin == null ||
                        !connection.hasAccountProfile,
                    enabled:
                        !signedIn &&
                        !busy &&
                        connection.canConnect &&
                        !connection.hasAccountProfile,
                    onChanged: (edited) => setState(() => _edited = edited),
                  ),
                if (signedIn) Text(s.serverImportToReplace),
                if (_submitting) const LinearProgressIndicator(),
              ],
            ),
          ),
          actions: [
            Row(
              mainAxisSize: MainAxisSize.min,
              spacing: 8,
              children: [
                if (connection.hasAccountProfile)
                  Flexible(
                    child: TextButton(
                      key: const ValueKey('server-export-login'),
                      onPressed: busy ? null : _exportLoginProfile,
                      child: Text(
                        s.serverLoginProfileExport,
                        textAlign: TextAlign.center,
                      ),
                    ),
                  ),
                if (connection.canForget && !signedIn)
                  Flexible(
                    child: TextButton(
                      key: const ValueKey('server-clear'),
                      onPressed: busy ? null : _clear,
                      child: Text(s.accountForget, textAlign: TextAlign.center),
                    ),
                  ),
                Flexible(
                  child: TextButton(
                    key: const ValueKey('server-close'),
                    onPressed: busy ? null : () => Navigator.of(context).pop(),
                    child: Text(s.close, textAlign: TextAlign.center),
                  ),
                ),
              ],
            ),
            if (canVerify)
              OutlinedButton(
                key: const ValueKey('server-check'),
                onPressed: !busy && connection.canCheck
                    ? () => _run(() async {
                        if (!await connection.recheckConnection()) {
                          throw const AccountFailure(
                            code: 'server_check_failed',
                          );
                        }
                      })
                    : null,
                child: Text(s.serverVerify),
              )
            else
              FilledButton(
                key: const ValueKey('server-save'),
                onPressed: !busy && connection.canConnect ? _save : null,
                child: Text(s.save),
              ),
          ],
        ),
      );
    },
  );
}

class _SavedServerFields extends StatelessWidget {
  const _SavedServerFields({
    required this.displayOrigin,
    required this.strings,
    required this.details,
    required this.onToggleDetails,
  });

  final String displayOrigin;
  final ClientStrings strings;
  final bool details;
  final VoidCallback? onToggleDetails;

  @override
  Widget build(BuildContext context) => Card(
    margin: EdgeInsets.zero,
    child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        ListTile(
          leading: const BrandLogo(BrandLogo.server),
          title: Text(strings.serverAddress),
          subtitle: SelectableText(displayOrigin),
        ),
        ListTile(
          key: const ValueKey('server-connection-details'),
          leading: const Icon(Icons.verified_user_outlined),
          title: Text(strings.serverConnectionDetails),
          trailing: Icon(details ? Icons.expand_less : Icons.expand_more),
          onTap: onToggleDetails,
        ),
      ],
    ),
  );
}

class _ConnectionStatus extends StatelessWidget {
  const _ConnectionStatus({
    required this.status,
    required this.available,
    required this.cleared,
    required this.label,
  });

  final ServerStatus status;
  final bool available;
  final bool cleared;
  final String label;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final (icon, background, foreground) = switch ((available, status)) {
      (true, _) when cleared || status == ServerStatus.checked => (
        Icons.check_circle_outline,
        colors.primaryContainer,
        colors.onPrimaryContainer,
      ),
      (false, _) ||
      (_, ServerStatus.checkFailed || ServerStatus.restoreFailed) => (
        Icons.error_outline,
        colors.errorContainer,
        colors.onErrorContainer,
      ),
      _ => (
        Icons.info_outline,
        colors.surfaceContainerHighest,
        colors.onSurfaceVariant,
      ),
    };
    return DecoratedBox(
      key: const ValueKey('server-connection-status'),
      decoration: BoxDecoration(
        color: background,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
        child: Row(
          spacing: 10,
          children: [
            Icon(icon, color: foreground, size: 20),
            Expanded(
              child: Text(
                label,
                style: theme.textTheme.titleSmall?.copyWith(color: foreground),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _ServerProfileFields extends StatefulWidget {
  const _ServerProfileFields({
    super.key,
    required this.strings,
    required this.enabled,
    required this.initial,
    required this.showOrigin,
    required this.onChanged,
  });

  final ClientStrings strings;
  final bool enabled;
  final Map<String, dynamic> initial;
  final bool showOrigin;
  final ValueChanged<bool> onChanged;

  @override
  State<_ServerProfileFields> createState() => _ServerProfileFieldsState();
}

class _ServerProfileFieldsState extends State<_ServerProfileFields> {
  static const _limits = {
    'origin': AccountConnection.maxOriginLength,
    'address': 15,
    'certificate': 64,
    'roots': 32768,
    'crls': 32768,
    'crl_sha256': 64,
  };
  late final _inputs = {
    for (final name in _limits.keys)
      name: TextEditingController(text: _initial(name)),
  };

  String _initial(String name) {
    final value = widget.initial[name];
    return value is String ? value : '';
  }

  void _changed(String name) {
    if (name == 'origin') setState(() {});
    widget.onChanged(
      _inputs.entries.any((entry) => entry.value.text != _initial(entry.key)),
    );
  }

  bool get _needsAddress {
    final host = Uri.tryParse(_inputs['origin']!.text.trim())?.host ?? '';
    return host.isNotEmpty &&
        host != 'localhost' &&
        parseServerIPv4(host) == null;
  }

  @override
  void dispose() {
    for (final input in _inputs.values) {
      input.dispose();
    }
    super.dispose();
  }

  List<String> get missingFields => [
    for (final (name, label) in _transportFields)
      if (_inputs[name]!.text.trim().isEmpty) label,
  ];

  ({String origin, Uint8List bytes})? read() {
    if (missingFields.isNotEmpty) return null;
    final fields = {
      'id': 'ekdys-client',
      for (final (key, _) in _transportFields)
        key: key == 'roots' || key == 'crls'
            ? _inputs[key]!.text
            : _inputs[key]!.text.trim(),
    };
    return (origin: fields['origin']!, bytes: utf8.encode(jsonEncode(fields)));
  }

  List<(String, String)> get _transportFields {
    final s = widget.strings;
    return [
      ('origin', s.serverAddress),
      if (_needsAddress) ('address', s.serverIpv4),
      ('certificate', s.serverCertificateDigest),
      ('roots', s.serverCaCertificate),
      ('crls', s.serverCrl),
      ('crl_sha256', s.serverCrlDigest),
    ];
  }

  @override
  Widget build(BuildContext context) => Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      for (final (name, label) in _transportFields) ...[
        if (widget.showOrigin || name != 'origin') ...[
          _field(name, label),
          const SizedBox(height: 8),
        ],
      ],
    ],
  );

  Widget _field(String name, String label) {
    final multiline = name == 'roots' || name == 'crls';
    return TextFormField(
      key: ValueKey('server-$name-input'),
      controller: _inputs[name],
      readOnly: !widget.enabled,
      autocorrect: false,
      enableSuggestions: false,
      minLines: multiline ? 2 : 1,
      maxLines: multiline ? 3 : 1,
      keyboardType: switch (name) {
        'roots' || 'crls' => TextInputType.multiline,
        'origin' || 'address' => TextInputType.url,
        _ => TextInputType.text,
      },
      inputFormatters: [LengthLimitingTextInputFormatter(_limits[name])],
      decoration: InputDecoration(labelText: label),
      onChanged: (_) => _changed(name),
    );
  }
}
