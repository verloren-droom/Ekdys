import 'dart:async';
import 'dart:ui';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'host_channel.dart';

/// Presentation-only access to the native window on the existing engine.
final class WorkspaceWindow {
  WorkspaceWindow(this.onClosed) {
    _callbacks.bind(this, _handle);
  }

  static const _channel = MethodChannel('app.ekdys/workspace-window');
  static final _callbacks = HostCallbacks<WorkspaceWindow>(_channel);
  final ValueChanged<int> onClosed;
  bool get _current => _callbacks.owns(this);

  Future<bool> available() async =>
      _current && await _channel.probe<bool>('supported') == true && _current;

  Future<FlutterView?> open(String title) async {
    if (!_current) return null;
    final id = await _channel.invokeMethod<int>('open', title);
    if (id == null) return null;

    FlutterView? find() => PlatformDispatcher.instance.views
        .where((view) => view.viewId == id)
        .firstOrNull;
    var view = find();
    if (_current && view == null) {
      await WidgetsBinding.instance.endOfFrame;
      view = find();
    }
    if (_current && view != null) return view;
    // The runner created a view but it was never handed off to a workspace.
    await close(id);
    return null;
  }

  Future<void> focus(int id) async {
    if (_current) await _channel.invokeMethod<void>('focus', id);
  }

  Future<void> focusMain() async {
    if (_current) await _channel.invokeMethod<void>('focusMain');
  }

  Future<void> close(int id) => _channel.invokeMethod<void>('close', id);

  Future<void> _handle(MethodCall call) async {
    final id = call.arguments;
    if (id is! int || (call.method != 'closed' && call.method != 'detach')) {
      throw MissingPluginException();
    }
    onClosed(id);
    if (call.method == 'detach') await _waitForRemoval();
  }

  // endOfFrame only confirms submission. Wait for the raster thread before
  // allowing the native host to destroy the departing view.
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
    _callbacks.release(this);
  }
}
