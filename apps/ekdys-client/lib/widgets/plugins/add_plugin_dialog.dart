import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/bundled_cli_command.dart';
import '../../bridge/plugin_inspection.dart';
import '../../bridge/plugin_library.dart';
import '../../bridge/plugin_progress.dart';
import '../../plugin_file_picker.dart';
import '../../selected_file.dart';
import '../../sha256.dart';
import '../../strings.dart';
import '../client_notice.dart';
import 'plugin_package_dialogs.dart';
import 'plugin_progress_indicator.dart';

class AddPluginDialog extends StatefulWidget {
  const AddPluginDialog({
    super.key,
    required this.library,
    required this.strings,
    this.inspector,
    this.selection,
  });

  final PluginLibrary library;
  final ClientStrings strings;
  final LocalPluginInspector? inspector;
  final LocalPluginSelection? selection;

  @override
  State<AddPluginDialog> createState() => _AddPluginDialogState();
}

class _AddPluginDialogState extends State<AddPluginDialog> {
  final _form = GlobalKey<FormState>();
  final _address = TextEditingController();
  final _digest = TextEditingController();
  late LocalPluginSelection? _selection = widget.selection;
  PluginDirectorySelection? _directory;
  bool _network = false;
  bool _working = false;
  bool _showDigest = false;

  @override
  void initState() {
    super.initState();
    if (_selection == null) _loadDirectorySelection();
  }

  @override
  void dispose() {
    _address.dispose();
    _digest.dispose();
    super.dispose();
  }

  Future<void> _loadDirectorySelection() async {
    final mode = await pluginDirectorySelection();
    if (mounted && mode != null) setState(() => _directory = mode);
  }

  Future<void> _chooseLocal({bool folder = false}) async {
    setState(() => _working = true);
    try {
      final selection = await pickLocalPlugin(folder: folder);
      if (!mounted || selection == null) return;
      setState(() {
        _selection = selection;
        _digest.clear();
      });
    } on PlatformException catch (error) {
      if (mounted) await _reportFailure(widget.strings.addPlugin, error.code);
    } on FormatException catch (error) {
      if (mounted) {
        await _reportFailure(widget.strings.addPlugin, error.message);
      }
    } finally {
      if (mounted) setState(() => _working = false);
    }
  }

  Future<void> _submit() async {
    if (_working || !_form.currentState!.validate()) return;
    final digest = _digest.text.trim().toLowerCase();
    final expected = digest.isEmpty ? null : digest;
    final inspector = widget.inspector;
    if (inspector == null) {
      await _install(expected);
    } else if (_selection case final selection?) {
      await _inspect(inspector, selection, expected);
    }
  }

  Future<void> _install(String? digest) async {
    final s = widget.strings;
    final selected = _selection;
    String? failure;
    setState(() => _working = true);
    try {
      await WidgetsBinding.instance.endOfFrame;
      if (!mounted) return;
      if (_network) {
        await widget.library.installNetwork(_address.text.trim(), digest);
      } else if (selected case (
        archive: true,
        name: _,
        path: final path,
        files: final files,
      )) {
        final bytes =
            files?['archive'] ??
            await readSelectedFile(
              XFile(path!),
              limit: maxPluginArchiveBytes,
              error: 'package_unreadable',
            );
        if (!mounted) return;
        await widget.library.installArchive(bytes, digest);
      } else if (selected?.files case final files?) {
        await widget.library.installSelected(
          files['manifest']!,
          files['source']!,
          digest,
          resources: files['resources'],
        );
      } else if (selected?.path case final path?) {
        await widget.library.installLocal(path, digest);
      } else {
        return;
      }
      failure = widget.library.error;
      if (mounted && failure == null) {
        showClientSuccess(context, s.pluginInstalled);
        Navigator.of(context).pop();
      }
    } on PlatformException catch (error) {
      failure = error.code;
    } on FormatException catch (error) {
      failure = error.message;
    } catch (_) {
      failure = 'plugin_install_failed';
    } finally {
      if (mounted) setState(() => _working = false);
    }
    if (mounted && failure != null) await _reportFailure(s.addPlugin, failure);
  }

  Future<void> _inspect(
    LocalPluginInspector inspect,
    LocalPluginSelection selection,
    String? digest,
  ) async {
    final s = widget.strings;
    final selectedPath = selection.path;
    final archive = selection.archive;
    PluginInspection? inspected;
    var failure = 'plugin_inspection_failed';
    setState(() => _working = true);
    try {
      if (selectedPath != null) {
        inspected = await inspect(
          selectedPath,
          archive: archive,
          expectedPackageSha256: archive ? null : digest,
          expectedArchiveSha256: archive ? digest : null,
        );
      }
    } on FormatException catch (error) {
      if (_isDigestMismatch(error.message)) failure = error.message;
    } on Exception {
      // Report the failure once the progress indicator is dismissed.
    } finally {
      if (mounted) setState(() => _working = false);
    }
    if (!mounted) return;
    final report = inspected;
    final path = selectedPath;
    if (report == null || path == null) {
      await _reportFailure(s.inspectLocalPlugin, failure);
      return;
    }
    final check = archive ? null : widget.library.localUpdateChecker;
    await showDialog<void>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(s.inspectLocalPlugin),
        scrollable: true,
        content: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            SelectableText(report.name),
            const SizedBox(height: 4),
            Text('${s.pluginVersion} ${report.version}'),
            if (digest != null) ...[
              const SizedBox(height: 12),
              Text(s.pluginDigestVerified),
            ],
            const SizedBox(height: 16),
            Text(s.pluginContentSha256),
            SelectableText(report.sha256),
            if (report.archiveSha256 case final digest?) ...[
              const SizedBox(height: 12),
              Text(s.pluginArchiveSha256),
              SelectableText(digest),
            ],
          ],
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(s.close),
          ),
          if (check != null)
            OutlinedButton(
              key: const ValueKey('check-local-plugin-update'),
              onPressed: () =>
                  _checkInspectedUpdate(context, path, report, check),
              child: Text(s.checkUpdates),
            ),
        ],
      ),
    );
  }

  Future<void> _checkInspectedUpdate(
    BuildContext context,
    String path,
    PluginInspection report,
    LocalPluginUpdateChecker check,
  ) async {
    final s = widget.strings;
    final cancellation = CliCommandCancellation();
    try {
      // The command can fail before the dialog's first frame.
      final pending = check(path, report.sha256, cancellation)..ignore();
      await showPluginUpdateDialog<Never>(
        context,
        strings: s,
        plugin: report.name,
        check: pending,
        failure: (error) => switch (error) {
          FormatException(message: 'package_reference_mismatch') =>
            s.pluginLibraryError('package_reference_mismatch'),
          FormatException(message: 'package_operation_unavailable') =>
            s.pluginInstalledUpdateUnavailable,
          _ => s.pluginUpdateCheckFailed,
        },
      );
    } finally {
      cancellation.cancel();
    }
  }

  bool _isDigestMismatch(String code) =>
      code == 'package_reference_mismatch' ||
      code == 'package_archive_reference_mismatch';

  Future<bool?> _reportFailure(String title, String code) {
    final s = widget.strings;
    final mismatch = _isDigestMismatch(code);
    return _notice(
      mismatch ? s.pluginVerificationWarning : title,
      s.pluginLibraryError(code),
      kind: mismatch ? NoticeKind.warning : NoticeKind.error,
    );
  }

  Future<bool?> _notice(
    String title,
    String message, {
    String? continueLabel,
    NoticeKind kind = NoticeKind.error,
  }) => showClientNotice(
    context,
    kind: kind,
    title: title,
    message: message,
    dismissLabel: continueLabel == null
        ? widget.strings.close
        : widget.strings.cancel,
    confirmLabel: continueLabel,
  );

  String _digestLabel(ClientStrings strings) {
    if (!_network) {
      return _selection?.archive == true
          ? strings.pluginArchiveSha256
          : strings.pluginContentSha256;
    }
    final address = Uri.tryParse(_address.text.trim());
    final path = address?.path.toLowerCase() ?? '';
    if (path.endsWith('.tar.gz') || path.endsWith('.tgz')) {
      return strings.pluginArchiveSha256;
    }
    return strings.pluginPackageDigest;
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final inspecting = widget.inspector != null;
    final canChooseFolder =
        _directory == PluginDirectorySelection.path ||
        _directory == PluginDirectorySelection.folder;
    final title = inspecting ? s.inspectLocalPlugin : s.addPlugin;
    final textScale = MediaQuery.textScalerOf(context).scale(14) / 14;
    final narrow = MediaQuery.sizeOf(context).width < 440 * textScale;
    final ready = _network || _selection != null;
    final cancel = TextButton(
      onPressed: _working ? null : () => Navigator.of(context).pop(),
      child: Text(s.cancel),
    );
    final submit = FilledButton(
      key: const ValueKey('submit-add-plugin'),
      onPressed: _working
          ? null
          : ready
          ? _submit
          : _chooseLocal,
      child: Text(
        ready ? title : s.chooseLocalPlugin,
        textAlign: TextAlign.center,
      ),
    );

    return PopScope(
      canPop: !_working,
      child: AlertDialog(
        title: Text(title),
        scrollable: true,
        content: SizedBox(
          width: 420,
          child: Form(
            key: _form,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              children: [
                if (!inspecting && widget.selection == null)
                  Wrap(
                    spacing: 8,
                    children: [
                      for (final (network, label) in [
                        (false, s.localPlugin),
                        (true, s.networkPlugin),
                      ])
                        ChoiceChip(
                          label: Text(label),
                          selected: _network == network,
                          onSelected: _working
                              ? null
                              : (_) {
                                  setState(() {
                                    _network = network;
                                    _showDigest = false;
                                    _digest.clear();
                                  });
                                },
                        ),
                    ],
                  ),
                if (inspecting) Text(s.pluginExecutionUnavailable),
                const SizedBox(height: 12),
                if (_network)
                  TextFormField(
                    key: const ValueKey('plugin-input-url'),
                    controller: _address,
                    enabled: !_working,
                    autocorrect: false,
                    enableSuggestions: false,
                    keyboardType: TextInputType.url,
                    inputFormatters: [LengthLimitingTextInputFormatter(1024)],
                    decoration: InputDecoration(
                      labelText: s.pluginNetworkUrl,
                      hintText: s.pluginNetworkUrlHint,
                    ),
                    validator: (value) =>
                        switch (Uri.tryParse(value?.trim() ?? '')) {
                          Uri(scheme: 'https', hasAuthority: true) => null,
                          _ => s.pluginLibraryError('package_source_invalid'),
                        },
                    onChanged: (_) {
                      if (_showDigest) setState(() {});
                    },
                  )
                else ...[
                  if (_selection case final selection?)
                    Text(
                      selection.name,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                    )
                  else
                    Text(s.pluginLocalSelectionHint),
                  if (widget.selection == null &&
                      (_selection != null || canChooseFolder))
                    Wrap(
                      spacing: 8,
                      children: [
                        if (_selection != null)
                          TextButton(
                            onPressed: _working ? null : _chooseLocal,
                            child: Text(s.chooseLocalPlugin),
                          ),
                        if (canChooseFolder)
                          TextButton(
                            onPressed: _working
                                ? null
                                : () => _chooseLocal(folder: true),
                            child: Text(s.chooseFolder),
                          ),
                      ],
                    ),
                ],
                if (ready && !_showDigest && !_working)
                  Align(
                    alignment: AlignmentDirectional.centerStart,
                    child: TextButton(
                      onPressed: () => setState(() => _showDigest = true),
                      child: Text(s.pluginPackageDigest),
                    ),
                  ),
                if (ready && _showDigest)
                  Padding(
                    padding: const EdgeInsets.only(top: 12),
                    child: TextFormField(
                      key: const ValueKey('plugin-input-sha256'),
                      controller: _digest,
                      enabled: !_working,
                      autocorrect: false,
                      enableSuggestions: false,
                      inputFormatters: [LengthLimitingTextInputFormatter(64)],
                      decoration: InputDecoration(labelText: _digestLabel(s)),
                      validator: (value) {
                        final digest = value?.trim().toLowerCase() ?? '';
                        return digest.isEmpty || isSha256Hex(digest)
                            ? null
                            : s.pluginDigestInvalid;
                      },
                    ),
                  ),
                if (ready && !inspecting && !_working)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: Text(s.pluginInstallNotice),
                  ),
                if (_working)
                  if (!inspecting)
                    PluginProgressIndicator(
                      progress: widget.library.progress,
                      initial: _network
                          ? PluginStage.checking
                          : PluginStage.reading,
                      strings: s,
                    )
                  else
                    Padding(
                      padding: const EdgeInsets.only(top: 12),
                      child: LinearProgressIndicator(
                        semanticsLabel: s.pluginProgressLabel(
                          PluginStage.reading,
                        ),
                      ),
                    ),
              ],
            ),
          ),
        ),
        actions: [
          if (narrow)
            Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [submit, const SizedBox(height: 4), cancel],
            )
          else ...[
            cancel,
            submit,
          ],
        ],
      ),
    );
  }
}
