import 'dart:io';
import 'dart:ui';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

/// Presentation-only access to the native window on the existing engine.
final class WorkspaceWindow {
  WorkspaceWindow(this.onClosed) {
    if (supported) _channel.setMethodCallHandler(_handle);
  }

  static const _channel = MethodChannel('app.ekdys/workspace-window');
  static bool get supported => Platform.isMacOS;
  final ValueChanged<int> onClosed;

  Future<bool> available() async {
    if (!supported) return false;
    try {
      return await _channel.invokeMethod<bool>('supported') == true;
    } on MissingPluginException {
      return false;
    }
  }

  Future<FlutterView?> open(String title) async {
    final id = await _channel.invokeMethod<int>('open', title);
    if (id == null) return null;
    FlutterView? find() => PlatformDispatcher.instance.views
        .where((view) => view.viewId == id)
        .firstOrNull;
    var view = find();
    if (view == null) {
      await WidgetsBinding.instance.endOfFrame;
      view = find();
    }
    if (view == null) await close(id);
    return view;
  }

  Future<void> focus(int id) => _channel.invokeMethod<void>('focus', id);

  Future<void> focusMain() => _channel.invokeMethod<void>('focusMain');

  Future<void> close(int id) => _channel.invokeMethod<void>('close', id);

  Future<void> _handle(MethodCall call) async {
    if (call case MethodCall(method: 'closed', arguments: final int id)) {
      onClosed(id);
    } else {
      throw MissingPluginException();
    }
  }

  void dispose() {
    if (supported) _channel.setMethodCallHandler(null);
  }
}
