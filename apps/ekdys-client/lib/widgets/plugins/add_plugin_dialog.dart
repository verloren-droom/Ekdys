import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bounded_json.dart';
import '../../bridge/plugin_inspection.dart';
import '../../bridge/plugin_library.dart';
import '../../bridge/plugin_progress.dart';
import '../../selected_file.dart';
import '../../sha256.dart';
import '../../strings.dart';
import '../client_notice.dart';
import 'plugin_archive_picker.dart';
import 'plugin_progress_indicator.dart';

enum _PluginSource { directory, archive, github }

const _platform = MethodChannel('app.ekdys/client');

Future<Uint8List?> _selectArchive() async {
  if (Platform.isMacOS || Platform.isAndroid) {
    return _platform.invokeMethod<Uint8List>('selectPluginArchive');
  }
  final file = await pickPluginArchive();
  if (file == null) return null;
  return readSelectedFile(
    file,
    limit: maxPluginArchiveBytes,
    error: 'package_unreadable',
  );
}

class AddPluginDialog extends StatefulWidget {
  const AddPluginDialog({
    super.key,
    required this.library,
    required this.strings,
    this.inspector,
    this.inspectionSource,
    this.droppedPluginId,
    this.droppedFiles,
  }) : assert(inspector == null || droppedFiles == null),
       assert(inspectionSource == null || inspector != null);

  final PluginLibrary library;
  final ClientStrings strings;
  final LocalPluginInspector? inspector;
  final ({String path, bool archive})? inspectionSource;
  final String? droppedPluginId;
  final Map<String, Uint8List>? droppedFiles;

  @override
  State<AddPluginDialog> createState() => _AddPluginDialogState();
}

class _AddPluginDialogState extends State<AddPluginDialog> {
  static const _referenceLimit = 512;

  final _form = GlobalKey<FormState>();
  final _values = <String, String>{};
  _PluginSource _source = Platform.isAndroid
      ? _PluginSource.archive
      : _PluginSource.directory;
  bool _working = false;
  bool get _github => _source == _PluginSource.github;
  bool get _usesLocalArchive =>
      _source == _PluginSource.archive && widget.droppedFiles == null;
  bool get _usesArchive =>
      _usesLocalArchive || widget.droppedFiles?.containsKey('archive') == true;

  ({String archive, String package}) _parseReference(String input) {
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

  Future<void> _install() async {
    if (_working) return;
    _form.currentState!.save();
    final s = widget.strings;
    if (_github && (_values['url'] ?? '').isEmpty) {
      await _notice(
        s.addPlugin,
        s.pluginLibraryError('package_source_invalid'),
      );
      return;
    }
    String? failure;
    try {
      final input = _values[_usesArchive ? 'archiveReference' : 'sha256'] ?? '';
      ({String archive, String package})? reference;
      String? sha256;
      if (input.isNotEmpty) {
        try {
          if (_usesArchive) {
            reference = _parseReference(input);
            sha256 = reference.package;
          } else if (isSha256Hex(input)) {
            sha256 = input;
          } else {
            throw const FormatException('plugin_package_digest_invalid');
          }
        } on FormatException {
          await _notice(s.pluginVerificationWarning, s.pluginDigestInvalid);
          return;
        }
      }
      final approved = await _notice(
        input.isEmpty ? s.pluginVerificationWarning : s.addPlugin,
        input.isEmpty
            ? '${s.pluginDigestMissing}\n\n${s.pluginInstallNotice}'
            : s.pluginInstallNotice,
        continueLabel: input.isEmpty ? s.continueAction : s.verifyAndContinue,
        kind: input.isEmpty ? NoticeKind.warning : NoticeKind.information,
      );
      if (approved != true || !mounted) return;
      setState(() => _working = true);
      await WidgetsBinding.instance.endOfFrame;
      if (!mounted) return;
      final files = widget.droppedFiles;
      var archive = files?['archive'];
      if (_usesLocalArchive) {
        archive = await _selectArchive();
        if (archive == null || !mounted) return;
      }
      if (_github) {
        await widget.library.installGithub(_values['url']!, sha256);
      } else if (archive != null) {
        await widget.library.installArchive(
          archive,
          reference?.archive,
          sha256,
        );
      } else if (files != null) {
        await widget.library.installSelected(
          files['manifest']!,
          files['source']!,
          sha256,
          resources: files['resources'],
        );
      } else if (Platform.isMacOS) {
        final selection = await _platform.invokeMapMethod<String, Uint8List>(
          'selectPackage',
        );
        if (selection == null || !mounted) return;
        final manifest = selection['manifest'];
        final source = selection['source'];
        if (manifest == null || source == null) {
          throw const FormatException('package_selection_invalid');
        }
        await widget.library.installSelected(
          manifest,
          source,
          sha256,
          resources: selection['resources'],
        );
      } else {
        final directory = await getDirectoryPath();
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
      final mismatch =
          failure == 'package_reference_mismatch' ||
          failure == 'package_archive_reference_mismatch';
      await _notice(
        mismatch ? s.pluginVerificationWarning : s.addPlugin,
        s.pluginLibraryError(failure),
        kind: mismatch ? NoticeKind.warning : NoticeKind.error,
      );
    }
  }

  Future<void> _inspect(LocalPluginInspector inspect) async {
    if (_working) return;
    setState(() => _working = true);
    final s = widget.strings;
    final source = widget.inspectionSource;
    final archive = source?.archive ?? _usesLocalArchive;
    PluginInspection? inspected;
    try {
      final path =
          source?.path ??
          (archive
              ? (await pickPluginArchive())?.path
              : await getDirectoryPath());
      if (path == null || !mounted) return;
      inspected = await inspect(path, archive: archive);
    } on Exception {
      // Report picker and CLI failures after dismissing the progress indicator.
    } finally {
      if (mounted) setState(() => _working = false);
    }
    if (!mounted) return;
    final report = inspected;
    if (report == null) {
      await _notice(s.inspectLocalPlugin, s.pluginInspectionFailed);
      return;
    }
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
        ],
      ),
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
      onPressed: _working
          ? null
          : inspect == null
          ? _install
          : () => _inspect(inspect),
      child: Text(
        widget.inspectionSource != null
            ? s.inspectLocalPlugin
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
    }) => Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: TextFormField(
        key: ValueKey('plugin-input-$name'),
        enabled: !_working,
        autocorrect: false,
        enableSuggestions: false,
        keyboardType: keyboardType,
        inputFormatters: [LengthLimitingTextInputFormatter(limit)],
        decoration: InputDecoration(labelText: label),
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
                else if (dropped == null && widget.inspectionSource == null)
                  Wrap(
                    spacing: 8,
                    children: [
                      for (final (source, label) in [
                        if (!Platform.isAndroid)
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
                                      _source = source;
                                    });
                                  }
                                },
                        ),
                    ],
                  ),
                const SizedBox(height: 12),
                if (inspect != null) Text(s.pluginExecutionUnavailable),
                if (inspect == null && _github)
                  field(
                    'url',
                    s.githubRepository,
                    1024,
                    keyboardType: TextInputType.url,
                  ),
                if (inspect == null && _usesArchive)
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
                        _values['archiveReference'] = value!.trim(),
                  )
                else if (inspect == null)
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
