import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';

import 'selected_file.dart';

enum FileDropKind { plugin, theme, serverProfile, attachment }

typedef FileDropRegion = ({int view, FileDropKind kind, Rect rect});
typedef FileDropData = FutureOr<void> Function(Object? files, String? name);
typedef FileDropPath = FutureOr<void> Function(String path, bool directory);

/// Share capability detection and incoming messages across the views of one
/// engine. A registration owns its region and cannot outlive its widget.
final class FileDropRegistration {
  FileDropRegistration({
    required this.region,
    required this.highlight,
    required this.onData,
    required this.onPath,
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
  final FileDropData onData;
  final FileDropPath onPath;
  int _id = ++_nextId;
  FileDropRegion? _visible;
  (int, FileDropKind)? _identity;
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
      for (final entry in _targets.entries) {
        entry.value.highlight(
          ids.contains(entry.key) && entry.value._accepting,
        );
      }
      return;
    }
    if (call.method != 'drop') throw MissingPluginException();
    if (arguments is! Map) return;
    final target = _targets[arguments['id']];
    if (target == null || !target._accepting) {
      clearSelectedBytes(arguments['files']);
      return;
    }
    final kind = target._visible!.kind;
    target._delivering = true;
    try {
      target.highlight(false);
      if (target.paths) {
        if (arguments
            case {'path': final String path, 'directory': final bool directory}
            when arguments.length == 3 &&
                path.isNotEmpty &&
                path.length < 32768 &&
                !path.contains('\u0000') &&
                File(path).isAbsolute) {
          await target.onPath(path, directory);
        }
      } else {
        final name = arguments['name'];
        await target.onData(arguments['files'], name is String ? name : null);
      }
    } finally {
      target._delivering = false;
      // Imports borrow the payload for this call. Attachments and plugins
      // can transfer it to a longer-lived snapshot or an in-flight CLI write.
      if (target.paths ||
          kind == FileDropKind.theme ||
          kind == FileDropKind.serverProfile) {
        clearSelectedBytes(arguments['files']);
      }
    }
  }

  bool get _accepting =>
      !_closed && !_delivering && _visible != null && _visible == region();

  void update() {
    if (!connected) return;
    final next = region();
    if (_visible == next) return;
    if (next != null) {
      final identity = (next.view, next.kind);
      if (_identity != null && _identity != identity) {
        _targets.remove(_id);
        if (_visible != null) _publish(null);
        _id = ++_nextId;
        _targets[_id] = this;
        highlight(false);
      }
      _identity = identity;
    } else {
      highlight(false);
    }
    _visible = next;
    _publish(next);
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
