import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_library.dart';
import '../../platform/plugin_file_picker.dart';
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

  Future<void> _handle(DroppedFile file) async {
    if (!mounted || !_accepting) return;
    final library = widget.library;
    final strings = widget.strings;
    final LocalPluginSelection selection;
    try {
      selection = localPluginDrop(file);
    } on FormatException {
      return showClientError(
        context,
        strings,
        strings.pluginDropInvalid,
        title: strings.addPlugin,
      );
    }
    setState(() => _installing = true);
    try {
      await showDialog<void>(
        context: context,
        barrierDismissible: false,
        builder: (_) => AddPluginDialog(
          library: library,
          strings: strings,
          inspector: library.localInspector,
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
