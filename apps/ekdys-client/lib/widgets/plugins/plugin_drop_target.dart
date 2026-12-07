import '../../bounded_json.dart';

import 'dart:convert';

import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_inspection.dart';
import '../../bridge/plugin_library.dart';
import '../../bridge/plugin_metadata.dart';
import '../../bridge/plugin_progress.dart';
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

  Future<void> _handle(Object? files, String? _) async {
    if (!_accepting || !widget.library.available) return;
    final resourceBytes = files is Map ? files['resources'] : null;
    final selected = switch (files) {
      {'archive': final Uint8List archive}
          when files.length == 1 &&
              archive.isNotEmpty &&
              archive.length <= maxPluginArchiveBytes =>
        {'archive': archive},
      {'manifest': final Uint8List manifest, 'source': final Uint8List source}
          when (files.length == 2 ||
                  (files.length == 3 &&
                      resourceBytes is Uint8List &&
                      resourceBytes.isNotEmpty &&
                      resourceBytes.length <= maxPluginResourcesBytes)) &&
              manifest.isNotEmpty &&
              manifest.length <= maxPluginManifestBytes &&
              source.isNotEmpty &&
              source.length <= maxPluginSourceBytes =>
        {
          'manifest': manifest,
          'source': source,
          if (resourceBytes is Uint8List) 'resources': resourceBytes,
        },
      _ => null,
    };
    final manifest = selected?['manifest'];
    final pluginId = manifest == null ? null : _manifestId(manifest);
    if (selected == null || (manifest != null && pluginId == null)) {
      await showClientError(
        context,
        widget.strings,
        widget.strings.pluginDropInvalid,
        title: widget.strings.addPlugin,
      );
      return;
    }
    await _showDialog(droppedPluginId: pluginId, droppedFiles: selected);
  }

  String? _manifestId(Uint8List bytes) {
    try {
      final manifest = decodeBoundedObject(
        utf8.decode(bytes),
        maxBytes: maxPluginManifestBytes,
      );
      final id = manifest['id'];
      return isPluginId(id) ? id as String : null;
    } on FormatException {
      return null;
    }
  }

  Future<void> _inspect(String path, bool directory) async {
    final inspector = widget.library.localInspector;
    if (!_accepting || inspector == null) return;
    await _showDialog(
      inspector: inspector,
      inspectionSource: (path: path, archive: !directory),
    );
  }

  Future<void> _showDialog({
    String? droppedPluginId,
    Map<String, Uint8List>? droppedFiles,
    LocalPluginInspector? inspector,
    ({String path, bool archive})? inspectionSource,
  }) async {
    setState(() => _installing = true);
    try {
      await showDialog<void>(
        context: context,
        barrierDismissible: false,
        builder: (_) => AddPluginDialog(
          library: widget.library,
          strings: widget.strings,
          droppedPluginId: droppedPluginId,
          droppedFiles: droppedFiles,
          inspector: inspector,
          inspectionSource: inspectionSource,
        ),
      );
    } finally {
      if (mounted) setState(() => _installing = false);
    }
  }

  @override
  Widget build(BuildContext context) => FileDropTarget(
    kind: FileDropKind.plugin,
    enabled: _accepting,
    onDropped: _handle,
    onPathDropped: widget.library.localInspector == null ? null : _inspect,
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
