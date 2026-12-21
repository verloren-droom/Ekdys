import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_library.dart';
import '../../platform/plugin_file_picker.dart';
import '../../platform/selected_file.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../file_drop_target.dart';
import 'add_plugin_dialog.dart';

/// Only the visible plugin management surface accepts platform file drops.
class PluginDropTarget extends StatefulWidget {
  const PluginDropTarget({
    super.key,
    required this.library,
    required this.strings,
    required this.child,
  });

  final PluginLibrary library;
  final ClientStrings strings;
  final Widget child;

  @override
  State<PluginDropTarget> createState() => _PluginDropTargetState();
}

class _PluginDropTargetState extends State<PluginDropTarget> {
  bool _installing = false;

  bool get _accepting =>
      !_installing &&
      (widget.library.available || widget.library.localInspector != null) &&
      !widget.library.busy &&
      !widget.library.runtime.busy;

  Future<void> _handle(Object? files, String? name) async {
    if (!_accepting || !widget.library.available) {
      clearSelectedBytes(files);
      return;
    }
    await _select(() => localPluginFiles(name ?? '', files));
  }

  Future<void> _handlePath(String path, bool directory) async {
    if (!_accepting) return;
    await _select(() => localPluginPath(path, directory: directory));
  }

  Future<void> _select(LocalPluginSelection Function() read) async {
    final LocalPluginSelection selection;
    try {
      selection = read();
    } on FormatException {
      await showClientError(
        context,
        widget.strings,
        widget.strings.pluginDropInvalid,
        title: widget.strings.addPlugin,
      );
      return;
    }
    if (!mounted) {
      selection.clear();
      return;
    }
    setState(() => _installing = true);
    try {
      await showDialog<void>(
        context: context,
        barrierDismissible: false,
        builder: (_) => AddPluginDialog(
          library: widget.library,
          strings: widget.strings,
          inspector: widget.library.localInspector,
          selection: selection,
        ),
      );
    } finally {
      selection.clear();
      if (mounted) setState(() => _installing = false);
    }
  }

  @override
  Widget build(BuildContext context) => FileDropTarget(
    kind: FileDropKind.plugin,
    enabled: _accepting,
    onDropped: _handle,
    onPathDropped: _handlePath,
    highlight: DecoratedBox(
      decoration: BoxDecoration(
        border: Border.all(
          color: Theme.of(context).colorScheme.primary,
          width: 2,
        ),
      ),
      child: Center(
        child: Card(
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 12),
            child: Text(
              widget.library.localInspector == null
                  ? widget.strings.pluginDropHint
                  : widget.strings.pluginInspectDropHint,
            ),
          ),
        ),
      ),
    ),
    child: widget.child,
  );
}
