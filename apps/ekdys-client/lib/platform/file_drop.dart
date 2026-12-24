import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';

import 'selected_file.dart';

export 'selected_file.dart' show DroppedFile;

enum FileDropKind { plugin, theme, serverProfile, attachment }

typedef FileDropRegion = ({int view, FileDropKind kind, Rect rect});
typedef FileDropHandler = FutureOr<void> Function(DroppedFile file);

/// Share capability detection and incoming messages across the views of one
/// engine. A registration owns its region and cannot outlive its widget.
final class FileDropRegistration {
  FileDropRegistration({
    required this.region,
    required this.highlight,
    required this.onDropped,
  }) {
    // Register before the asynchronous probe. When the last view disappears
    // its pending probe must not block a subsequent window.
    if (_targets.isEmpty) _channel.setMethodCallHandler(_dispatch);
    _targets[_id] = this;
    ready = _connect();
  }

  static const _channel = MethodChannel('app.ekdys/file-drop');
  static final _targets = <int, FileDropRegistration>{};
  static Future<bool?>? _probe;
  static int _nextId = 0;

  late final Future<bool> ready;
  bool? _paths;
  bool get connected => !_closed && _paths != null;
  bool get paths => _paths == true;
  final FileDropRegion? Function() region;
  final void Function(bool) highlight;
  final FileDropHandler onDropped;
  int _id = ++_nextId;
  FileDropRegion? _visible;
  bool _delivering = false;
  bool _closed = false;

  static Future<bool?> _detect() async {
    try {
      return switch (await _channel.invokeMethod<Object>('payload')) {
        'path' => true,
        'files' => false,
        _ => null,
      };
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }

  Future<bool> _connect() async {
    final mode = await (_probe ??= _detect());
    if (_closed || mode == null) return false;
    _paths = mode;
    return true;
  }

  static Future<void> _dispatch(MethodCall call) async {
    final arguments = call.arguments;
    if (call.method == 'highlights' && arguments is List) {
      final ids = arguments.whereType<int>().toSet();
      for (final entry in _targets.entries.toList(growable: false)) {
        final target = entry.value;
        if (_targets[entry.key] != target) continue;
        target.highlight(ids.contains(entry.key) && target._accepting);
      }
      return;
    }
    if (call.method != 'drop') throw MissingPluginException();
    if (arguments is! Map) return;
    final id = arguments['id'];
    final target = id is int ? _targets[id] : null;
    if (target == null || !target._accepting) {
      clearSelectedBytes(arguments['files']);
      return;
    }
    final file = target._decode(arguments);
    if (file == null) {
      clearSelectedBytes(arguments['files']);
      return;
    }
    final observed = target._visible;
    target._delivering = true;
    try {
      target.highlight(false);
      if (_targets[id] == target &&
          observed == target._visible &&
          target._current) {
        await target.onDropped(file);
      }
    } finally {
      file.clear();
      target._delivering = false;
    }
  }

  DroppedFile? _decode(Map arguments) {
    if (paths) {
      if (arguments
          case {'path': final String path, 'directory': final bool directory}
          when arguments.length == 3 &&
              path.isNotEmpty &&
              path.length < 32768 &&
              !path.contains('\u0000') &&
              File(path).isAbsolute) {
        return DroppedFile.path(path, directory: directory);
      }
      return null;
    }
    final name = arguments['name'];
    if ((name != null && name is! String) ||
        !arguments.keys.every(const {'id', 'name', 'files'}.contains)) {
      return null;
    }
    return DroppedFile.files(arguments['files'], name: name as String?);
  }

  bool get _current => !_closed && _visible != null && _visible == region();
  bool get _accepting => !_delivering && _current;

  void update() {
    if (!connected) return;
    final next = region();
    final previous = _visible;
    if (previous == next) return;
    // A delayed native read must not target a hidden and reopened surface.
    final retired =
        previous != null &&
        (next == null ||
            previous.view != next.view ||
            previous.kind != next.kind);
    if (retired) {
      _publish(null);
      _targets.remove(_id);
      _id = ++_nextId;
      _targets[_id] = this;
    }
    _visible = next;
    if (next != null) _publish(next);
    if (retired) highlight(false);
  }

  void _publish(FileDropRegion? value) {
    // Channel order ensures the remove follows the last published rectangle.
    unawaited(
      _sendRegion([
        _id,
        if (value != null) ...[
          value.kind.name,
          value.view,
          value.rect.left,
          value.rect.top,
          value.rect.width,
          value.rect.height,
        ],
      ]),
    );
  }

  static Future<void> _sendRegion(List<Object> values) async {
    try {
      await _channel.invokeMethod<void>('region', values);
    } on MissingPluginException {
      // A closing engine may already have removed the host channel.
    } on PlatformException {
      // The host may have closed this particular view.
    }
  }

  void dispose() {
    if (_closed) return;
    _closed = true;
    _targets.remove(_id);
    if (_visible != null) _publish(null);
    _visible = null;
    if (_targets.isEmpty) {
      _channel.setMethodCallHandler(null);
      _probe = null;
    }
  }
}
