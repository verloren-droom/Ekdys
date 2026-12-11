import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bounded_json.dart';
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

enum _PluginSource { directory, archive, github }

typedef _PluginReference = ({String package, String? archive});

class AddPluginDialog extends StatefulWidget {
  const AddPluginDialog({
    super.key,
    required this.library,
    required this.strings,
    this.inspector,
    this.selectedPath,
    this.droppedPluginId,
    this.droppedFiles,
  }) : assert(inspector == null || droppedFiles == null),
       assert(selectedPath == null || droppedFiles == null);

  final PluginLibrary library;
  final ClientStrings strings;
  final LocalPluginInspector? inspector;
  final ({String path, bool archive})? selectedPath;
  final String? droppedPluginId;
  final Map<String, Uint8List>? droppedFiles;

  @override
  State<AddPluginDialog> createState() => _AddPluginDialogState();
}

class _AddPluginDialogState extends State<AddPluginDialog> {
  static const _referenceLimit = 512;

  final _form = GlobalKey<FormState>();
  final _values = <String, String>{};
  _PluginSource? _chosenSource;
  PluginDirectorySelection? _directory;
  _PluginSource get _source =>
      _chosenSource ??
      (_directory == null ? _PluginSource.archive : _PluginSource.directory);

  @override
  void initState() {
    super.initState();
    if (widget.droppedFiles == null && widget.selectedPath == null) {
      _loadDirectorySelection();
    }
  }

  Future<void> _loadDirectorySelection() async {
    final mode = await pluginDirectorySelection();
    if (mounted && mode != null) setState(() => _directory = mode);
  }

  bool _working = false;
  bool get _github => _source == _PluginSource.github;
  bool get _usesLocalArchive =>
      _source == _PluginSource.archive &&
      widget.droppedFiles == null &&
      widget.selectedPath == null;
  bool get _usesArchive =>
      widget.selectedPath?.archive ??
      (_usesLocalArchive ||
          widget.droppedFiles?.containsKey('archive') == true);

  _PluginReference? _readReference() {
    final input = _values[_usesArchive ? 'archiveReference' : 'sha256'] ?? '';
    if (input.isEmpty) return null;
    if (!_usesArchive) {
      if (isSha256Hex(input)) return (archive: null, package: input);
      throw const FormatException('plugin_package_digest_invalid');
    }
    final value = decodeBoundedObject(
      input,
      maxBytes: _referenceLimit,
      maxDepth: 1,
    );
    if (value
        case {
          'archiveSha256': final String archive,
          'sha256': final String digest,
        }
        when value.length == 2 && isSha256Hex(archive) && isSha256Hex(digest)) {
      return (archive: archive, package: digest);
    }
    throw const FormatException('plugin_archive_reference_invalid');
  }

  Future<void> _submit() async {
    if (_working) return;
    _chosenSource = _source;
    _form.currentState!.save();
    final s = widget.strings;
    if (_github && (_values['url'] ?? '').isEmpty) {
      await _notice(
        s.addPlugin,
        s.pluginLibraryError('package_source_invalid'),
      );
      return;
    }
    final _PluginReference? reference;
    try {
      reference = _readReference();
    } on FormatException {
      await _notice(s.pluginVerificationWarning, s.pluginDigestInvalid);
      return;
    }
    final inspect = widget.inspector;
    if (inspect == null) {
      await _install(reference);
    } else {
      await _inspect(inspect, reference);
    }
  }

  Future<void> _install(_PluginReference? reference) async {
    final s = widget.strings;
    String? failure;
    try {
      final approved = await _notice(
        reference == null ? s.pluginVerificationWarning : s.addPlugin,
        reference == null
            ? '${s.pluginDigestMissing}\n\n${s.pluginInstallNotice}'
            : s.pluginInstallNotice,
        continueLabel: reference == null
            ? s.continueAction
            : s.verifyAndContinue,
        kind: reference == null ? NoticeKind.warning : NoticeKind.information,
      );
      if (approved != true || !mounted) return;
      setState(() => _working = true);
      await WidgetsBinding.instance.endOfFrame;
      if (!mounted) return;
      var files = widget.droppedFiles;
      final sha256 = reference?.package;
      var archive = files?['archive'];
      final selected = widget.selectedPath;
      if (selected != null && selected.archive) {
        archive = await readSelectedFile(
          XFile(selected.path),
          limit: maxPluginArchiveBytes,
          error: 'package_unreadable',
        );
        if (!mounted) return;
      } else if (_usesLocalArchive) {
        archive = await selectPluginArchive();
        if (archive == null || !mounted) return;
      }
      if (!_github &&
          archive == null &&
          files == null &&
          selected == null &&
          _directory == PluginDirectorySelection.scoped) {
        files = await selectScopedPluginDirectory();
        if (files == null || !mounted) return;
      }
      if (_github) {
        await widget.library.installGithubRelease(_values['url']!, sha256);
      } else if (archive != null) {
        await widget.library.installArchive(
          archive,
          reference?.archive,
          sha256,
        );
      } else if (files != null) {
        final manifest = files['manifest'];
        final source = files['source'];
        if (manifest == null || source == null) {
          throw const FormatException('package_selection_invalid');
        }
        await widget.library.installSelected(
          manifest,
          source,
          sha256,
          resources: files['resources'],
        );
      } else {
        final directory = selected?.path ?? await getDirectoryPath();
        if (directory == null || !mounted) return;
        await widget.library.installLocal(directory, sha256);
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
    if (mounted && failure != null) {
      await _reportFailure(s.addPlugin, failure);
    }
  }

  Future<void> _inspect(
    LocalPluginInspector inspect,
    _PluginReference? reference,
  ) async {
    final s = widget.strings;
    final source = widget.selectedPath;
    final archive = _usesArchive;
    PluginInspection? inspected;
    String? selectedPath;
    var failure = 'plugin_inspection_failed';
    setState(() => _working = true);
    try {
      final path =
          source?.path ??
          (archive
              ? (await pickPluginArchive())?.path
              : await getDirectoryPath());
      if (path == null || !mounted) return;
      selectedPath = path;
      inspected = await inspect(
        path,
        archive: archive,
        expectedPackageSha256: reference?.package,
        expectedArchiveSha256: reference?.archive,
      );
    } on FormatException catch (error) {
      if (_isDigestMismatch(error.message)) failure = error.message;
    } on Exception {
      // Report picker and CLI failures after dismissing the progress indicator.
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
            SelectableText(report.id),
            const SizedBox(height: 4),
            Text('${s.pluginVersion} ${report.version}'),
            if (reference != null) ...[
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
        plugin: report.id,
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

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final dropped = widget.droppedFiles;
    final inspect = widget.inspector;
    final title = inspect == null ? s.addPlugin : s.inspectLocalPlugin;
    final cancel = TextButton(
      onPressed: _working ? null : () => Navigator.of(context).pop(),
      child: Text(s.cancel),
    );
    final submit = FilledButton(
      key: const ValueKey('submit-add-plugin'),
      onPressed: _working ? null : _submit,
      child: Text(
        widget.selectedPath != null
            ? title
            : inspect != null
            ? (_usesLocalArchive ? s.chooseArchive : s.chooseFolder)
            : _usesLocalArchive
            ? s.choosePluginArchive
            : dropped == null && !_github
            ? s.chooseLocalPlugin
            : s.addPlugin,
        textAlign: TextAlign.center,
      ),
    );
    final textScale = MediaQuery.textScalerOf(context).scale(14) / 14;
    final narrow = MediaQuery.sizeOf(context).width < 440 * textScale;
    Widget field(
      String name,
      String label,
      int limit, {
      TextInputType? keyboardType,
      String? hint,
    }) => Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: TextFormField(
        key: ValueKey('plugin-input-$name'),
        enabled: !_working,
        autocorrect: false,
        enableSuggestions: false,
        keyboardType: keyboardType,
        inputFormatters: [LengthLimitingTextInputFormatter(limit)],
        decoration: InputDecoration(labelText: label, hintText: hint),
        onSaved: (value) => _values[name] = value?.trim() ?? '',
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
                if (widget.droppedPluginId case final id?)
                  Text(id, maxLines: 2, overflow: TextOverflow.ellipsis)
                else if (widget.selectedPath case (
                  path: final path,
                  archive: _,
                ))
                  Text(
                    XFile(path).name,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                  )
                else if (dropped == null)
                  Wrap(
                    spacing: 8,
                    children: [
                      for (final (source, label) in [
                        if (_directory != null)
                          (_PluginSource.directory, s.localPlugin),
                        (_PluginSource.archive, s.localPluginArchive),
                        if (inspect == null)
                          (_PluginSource.github, s.githubPlugin),
                      ])
                        ChoiceChip(
                          label: Text(label),
                          selected: _source == source,
                          onSelected: _working
                              ? null
                              : (selected) {
                                  if (selected) {
                                    setState(() {
                                      _values.clear();
                                      _chosenSource = source;
                                    });
                                  }
                                },
                        ),
                    ],
                  ),
                const SizedBox(height: 12),
                if (inspect != null) ...[
                  Text(s.pluginExecutionUnavailable),
                  const SizedBox(height: 12),
                ],
                if (inspect == null && _github)
                  field(
                    'url',
                    s.githubReleaseUrl,
                    1024,
                    keyboardType: TextInputType.url,
                    hint: 'https://github.com/OWNER/REPO/releases/tag/plugin-NAME-v1.0.0',
                  ),
                if (_usesArchive)
                  TextFormField(
                    key: const ValueKey('plugin-input-archiveReference'),
                    enabled: !_working,
                    autocorrect: false,
                    enableSuggestions: false,
                    minLines: 2,
                    maxLines: 3,
                    inputFormatters: [
                      LengthLimitingTextInputFormatter(_referenceLimit),
                    ],
                    decoration: InputDecoration(
                      labelText: s.pluginArchiveReference,
                      hintText: s.pluginArchiveReferenceHint,
                      alignLabelWithHint: true,
                    ),
                    onSaved: (value) =>
                        _values['archiveReference'] = value?.trim() ?? '',
                  )
                else
                  field('sha256', s.pluginPackageDigest, 64),
                if (_working)
                  if (inspect == null)
                    PluginProgressIndicator(
                      progress: widget.library.progress,
                      initial: _github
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
