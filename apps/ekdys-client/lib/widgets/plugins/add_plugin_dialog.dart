import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../platform/bundled_cli_command.dart';
import '../../bridge/cli_connection.dart';
import '../../bridge/plugin_inspection.dart';
import '../../bridge/plugin_library.dart';
import '../../bridge/plugin_progress.dart';
import '../../platform/plugin_file_picker.dart';
import '../../platform/selected_file.dart' show SelectionFailure;
import '../../sha256.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../help_label.dart';
import 'local_plugin_picker.dart';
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
  final _picker = PluginFilePicker();
  final _readProgress = ValueNotifier<PluginProgress?>(null);
  final _address = TextEditingController();
  final _digest = TextEditingController();
  SelectedPlugin? _selection;
  LocalPluginSelection? _readingSelection;
  PluginSelection? _candidate;
  String? _inspectedPath;
  bool _closed = false;
  bool _choosing = false;
  bool _reading = false;
  bool get _busy => _working || _choosing || _reading;
  late bool _showSources = widget.selection == null;
  PluginDirectorySelection? _directory;
  bool _network = false;
  bool _working = false;

  @override
  void initState() {
    super.initState();
    _loadDirectorySelection();
    if (widget.selection case final selection?) {
      _reading = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !_closed) _readLocal(selection);
      });
    }
  }

  @override
  void dispose() {
    _closePicker();
    _readProgress.dispose();
    _address.dispose();
    _digest.dispose();
    super.dispose();
  }

  Future<void> _loadDirectorySelection() async {
    final mode = await pluginDirectorySelection();
    if (mounted && !_closed && mode != null) setState(() => _directory = mode);
  }

  void _releaseCandidate() {
    final candidate = _candidate;
    _candidate = null;
    if (candidate != null) {
      unawaited(widget.library.discardSelection(candidate));
    }
  }

  void _removeSelection() {
    _releaseCandidate();
    _selection = null;
    _inspectedPath = null;
    _showSources = true;
    _digest.clear();
  }

  void _closePicker() {
    if (_closed) return;
    _closed = true;
    _picker.cancel();
    _readingSelection?.clear();
    widget.selection?.clear();
    _releaseCandidate();
  }

  bool _current(PluginLibrary library, int generation) =>
      mounted &&
      !_closed &&
      widget.library == library &&
      library.runtime.generation == generation;

  Future<void> _chooseLocal({bool folder = false}) async {
    final library = widget.library;
    final generation = library.runtime.generation;
    bool current() => _current(library, generation);
    void cancelIfStale() {
      if (!current()) _picker.cancel();
    }

    setState(() => _choosing = true);
    library.runtime.addListener(cancelIfStale);
    try {
      final LocalPluginSelection? selection;
      try {
        selection = await _picker.pick(folder: folder, current: current);
      } finally {
        library.runtime.removeListener(cancelIfStale);
      }
      if (selection == null) return;
      if (!_current(library, generation)) {
        selection.clear();
        return;
      }
      await _readLocal(selection);
    } on SelectionFailure catch (error) {
      if (error != SelectionFailure.cancelled &&
          _current(library, generation)) {
        await _reportFailure(
          widget.strings.addPlugin,
          error == SelectionFailure.unavailable
              ? 'document_picker_unavailable'
              : 'package_unreadable',
        );
      }
    } on FormatException catch (error) {
      if (_current(library, generation)) {
        await _reportFailure(widget.strings.addPlugin, error.message);
      }
    } finally {
      if (mounted && !_closed) setState(() => _choosing = false);
    }
  }

  Future<void> _readLocal(LocalPluginSelection selection) async {
    _readingSelection = selection;
    _readProgress.value = null;
    setState(() => _reading = true);
    final library = widget.library;
    final generation = library.runtime.generation;
    final inspector = widget.inspector;
    PluginSelection? pending;
    String? failure;
    try {
      final PluginInspection report;
      if (inspector != null) {
        final path = selection.takePath();
        report = await inspector(path, archive: selection.archive);
        if (!_current(library, generation)) return;
        _inspectedPath = path;
      } else {
        bool current() => _current(library, generation);
        final digest = _digest.text.trim().toLowerCase();
        // The CLI already owns a candidate while the native grant is being
        // released. Transfer it to the dialog only after both steps succeed.
        await selection.withPackage((input) async {
          pending = await library.selectPackage(
            input,
            sha256: isSha256Hex(digest) ? digest : null,
            current: current,
            onProgress: (progress) {
              if (current()) _readProgress.value = progress;
            },
          );
        }, current: current);
        final candidate = pending!;
        if (!_current(library, candidate.generation)) return;
        _candidate = candidate;
        pending = null;
        report = candidate.package;
      }
      _selection = (
        package: report,
        source: selection.name,
        archiveBytes: _candidate?.archiveBytes,
      );
    } on CliOperationError catch (error) {
      failure = error.code;
    } on FormatException catch (error) {
      failure = error.message;
    } on Exception {
      failure = 'package_unreadable';
    } finally {
      if (pending case final candidate?) {
        unawaited(library.discardSelection(candidate));
      }
      selection.clear();
      _readingSelection = null;
      if (mounted && !_closed) setState(() => _reading = false);
    }
    if (_current(library, generation) && failure != null) {
      setState(() => _showSources = true);
      await _reportFailure(widget.strings.addPlugin, failure);
    }
  }

  Future<void> _submit() async {
    if (_busy || !_form.currentState!.validate()) return;
    final digest = _digest.text.trim().toLowerCase();
    final expected = digest.isEmpty ? null : digest;
    if (widget.inspector == null) {
      await _install(expected);
    } else if (_selection case final selection?) {
      await _inspect(selection.package, _inspectedPath!, expected);
    }
  }

  Future<void> _install(String? digest) async {
    final s = widget.strings;
    final candidate = _candidate;
    final library = widget.library;
    final generation = library.runtime.generation;
    bool current() => _current(library, generation);
    String? failure;
    setState(() => _working = true);
    try {
      await WidgetsBinding.instance.endOfFrame;
      if (!current()) return;
      if (_network) {
        await library.installNetwork(
          _address.text.trim(),
          digest,
          current: current,
        );
      } else if (candidate != null) {
        await library.installSelection(candidate, digest, current: current);
        // A busy runtime may refuse the install before the CLI consumes the
        // candidate. Discard by sequence only for the failed attempt.
        if (library.error == null) {
          _candidate = null;
        } else if (current()) {
          _removeSelection();
        }
      } else {
        return;
      }
      failure = library.error;
      if (mounted && current() && failure == null) {
        showClientSuccess(context, s.pluginInstalled);
        Navigator.of(context).pop();
      }
    } on FormatException catch (error) {
      failure = error.message;
    } catch (_) {
      failure = 'plugin_install_failed';
    } finally {
      if (mounted) setState(() => _working = false);
    }
    if (mounted && widget.library == library && failure != null) {
      await _reportFailure(s.addPlugin, failure);
    }
  }

  Future<void> _inspect(
    PluginInspection report,
    String path,
    String? digest,
  ) async {
    final s = widget.strings;
    final archive = report.archiveSha256 != null;
    if (digest != null && digest != (report.archiveSha256 ?? report.sha256)) {
      await _reportFailure(
        s.inspectLocalPlugin,
        archive
            ? 'package_archive_reference_mismatch'
            : 'package_reference_mismatch',
      );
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
    return showClientNotice(
      context,
      kind: mismatch ? NoticeKind.warning : NoticeKind.error,
      title: mismatch ? s.pluginVerificationWarning : title,
      message: s.pluginLibraryError(code),
      dismissLabel: s.close,
    );
  }

  String _digestLabel(ClientStrings strings) {
    if (!_network && _selection != null) {
      return _selection!.package.archiveSha256 != null
          ? strings.pluginArchiveSha256
          : strings.pluginContentSha256;
    }
    final path = _network
        ? Uri.tryParse(_address.text.trim())?.path.toLowerCase()
        : null;
    if (path != null) {
      if (path.endsWith('.tar.gz') || path.endsWith('.tgz')) {
        return strings.pluginArchiveSha256;
      }
      if (path.endsWith('/plugin.json')) return strings.pluginContentSha256;
    }
    return strings.pluginSha256;
  }

  void _switchSource(Set<bool> selected) {
    setState(() {
      _network = selected.single;
      _removeSelection();
    });
  }

  Widget _networkSource(ClientStrings s) => TextFormField(
    key: const ValueKey('plugin-input-url'),
    controller: _address,
    enabled: !_busy,
    autocorrect: false,
    enableSuggestions: false,
    keyboardType: TextInputType.url,
    textInputAction: TextInputAction.next,
    decoration: InputDecoration(
      labelText: s.pluginNetworkUrl,
      prefixIcon: const Icon(Icons.link, size: 20),
      hintText: 'https://',
      errorMaxLines: 3,
    ),
    validator: (value) => switch (Uri.tryParse(value?.trim() ?? '')) {
      Uri(scheme: 'https', host: final host) when host.isNotEmpty => null,
      _ => s.pluginLibraryError('package_source_invalid'),
    },
    onChanged: (_) => setState(() {}),
  );

  Widget _digestInput(ClientStrings s) => TextFormField(
    key: const ValueKey('plugin-input-sha256'),
    controller: _digest,
    enabled: !_busy,
    autocorrect: false,
    enableSuggestions: false,
    textDirection: TextDirection.ltr,
    decoration: InputDecoration(
      labelText: s.pluginPackageDigest(_digestLabel(s)),
      prefixIcon: const Icon(Icons.tag, size: 20),
      errorMaxLines: 3,
    ),
    validator: (value) {
      final digest = value?.trim().toLowerCase() ?? '';
      return digest.isEmpty || isSha256Hex(digest)
          ? null
          : s.pluginDigestInvalid;
    },
  );

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final inspecting = widget.inspector != null;
    final theme = Theme.of(context);
    final wide =
        MediaQuery.sizeOf(context).width >=
        440 * MediaQuery.textScalerOf(context).scale(1);
    final ready = _network
        ? _address.text.trim().isNotEmpty
        : _selection != null;
    final title = inspecting ? s.inspectLocalPlugin : s.addPlugin;
    final canCancel = !_working;
    return PopScope(
      canPop: canCancel,
      onPopInvokedWithResult: (popped, _) {
        if (popped) _closePicker();
      },
      child: AlertDialog(
        title: HelpLabel(
          message: switch ((_network, _selection, _directory)) {
            (true, _, _) => s.pluginNetworkUrlHint,
            (_, != null, _) => null,
            (_, _, null) => s.pluginFileHint,
            _ => s.pluginLocalSelectionHint,
          },
          child: Text(title),
        ),
        insetPadding: const EdgeInsets.symmetric(horizontal: 20, vertical: 24),
        scrollable: true,
        content: SizedBox(
          width: 420,
          child: Form(
            key: _form,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              spacing: 16,
              children: [
                if (inspecting)
                  Text(s.pluginExecutionUnavailable)
                else if (_showSources)
                  SegmentedButton<bool>(
                    expandedInsets: EdgeInsets.zero,
                    showSelectedIcon: false,
                    style: SegmentedButton.styleFrom(
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(12),
                      ),
                    ),
                    segments: [
                      ButtonSegment(
                        value: false,
                        icon: wide ? const Icon(Icons.folder_outlined) : null,
                        label: Text(s.localPlugin),
                      ),
                      ButtonSegment(
                        value: true,
                        icon: wide
                            ? const Icon(Icons.cloud_download_outlined)
                            : null,
                        label: Text(s.networkPlugin),
                      ),
                    ],
                    selected: {_network},
                    onSelectionChanged: _busy ? null : _switchSource,
                  ),
                if (_network)
                  _networkSource(s)
                else
                  LocalPluginPicker(
                    strings: s,
                    selection: _selection,
                    directory: _directory,
                    onChoose: _busy ? null : _chooseLocal,
                    onRemove: _busy ? null : () => setState(_removeSelection),
                  ),
                _digestInput(s),
                if (_working || _reading)
                  PluginProgressIndicator(
                    progress: _reading
                        ? _readProgress
                        : widget.library.progress,
                    initial: _network
                        ? PluginStage.checking
                        : PluginStage.reading,
                    strings: s,
                  )
                else if (!inspecting)
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    spacing: 8,
                    children: [
                      Icon(
                        Icons.shield_outlined,
                        size: 18,
                        color: theme.colorScheme.onSurfaceVariant,
                      ),
                      Expanded(
                        child: Text(
                          s.pluginInstallNotice,
                          style: theme.textTheme.bodySmall?.copyWith(
                            color: theme.colorScheme.onSurfaceVariant,
                          ),
                        ),
                      ),
                    ],
                  ),
              ],
            ),
          ),
        ),
        actions: [
          TextButton(
            onPressed: canCancel ? () => Navigator.of(context).pop() : null,
            child: Text(s.cancel),
          ),
          FilledButton(
            key: const ValueKey('submit-add-plugin'),
            onPressed: _busy || !ready ? null : _submit,
            child: Text(
              inspecting
                  ? s.inspectLocalPlugin
                  : _network
                  ? s.downloadAndInstall
                  : s.installPlugin,
              textAlign: TextAlign.center,
            ),
          ),
        ],
      ),
    );
  }
}
