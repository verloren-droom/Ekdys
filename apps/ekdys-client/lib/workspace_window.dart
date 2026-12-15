import 'dart:async';
import 'dart:ui';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

/// Presentation-only access to the native window on the existing engine.
final class WorkspaceWindow {
  WorkspaceWindow(this.onClosed) {
    _channel.setMethodCallHandler(_handle);
  }

  static const _channel = MethodChannel('app.ekdys/workspace-window');
  final ValueChanged<int> onClosed;

  Future<bool> available() async {
    try {
      return await _channel.invokeMethod<bool>('supported') == true;
    } on MissingPluginException {
      return false;
    } on PlatformException {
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
    final id = call.arguments;
    if (id is! int || (call.method != 'closed' && call.method != 'detach')) {
      throw MissingPluginException();
    }
    onClosed(id);
    if (call.method == 'detach') await _waitForRemoval();
  }

  // endOfFrame only confirms submission. GTK must also wait for the raster
  // thread to finish the last frame that contained the departing view.
  Future<void> _waitForRemoval() async {
    final binding = WidgetsBinding.instance;
    final rendered = Completer<void>();
    int? target;
    void onTimings(List<FrameTiming> timings) {
      final frame = target;
      if (frame != null && timings.any((t) => t.frameNumber >= frame)) {
        binding.removeTimingsCallback(onTimings);
        rendered.complete();
      }
    }

    binding.addTimingsCallback(onTimings);
    binding.scheduleForcedFrame();
    await binding.endOfFrame;
    target = binding.platformDispatcher.frameData.frameNumber;
    await rendered.future;
  }

  void dispose() {
    _channel.setMethodCallHandler(null);
  }
}
