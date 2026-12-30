import 'dart:async';
import 'dart:ui';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../diagnostics.dart';
import 'host_channel.dart';

/// Presentation-only access to the native window on the existing engine.
final class WorkspaceWindow {
  WorkspaceWindow(this.onClosed, {this.onIdle}) {
    _callbacks.bind(this, _handle);
  }

  static const _channel = MethodChannel('app.ekdys/workspace-window');
  static final _callbacks = HostCallbacks<WorkspaceWindow>(_channel);
  final ValueChanged<int> onClosed;
  final VoidCallback? onIdle;
  final _closing = <int, Future<void>>{};
  bool _retiring = false;
  bool get _current => !_retiring && _callbacks.owns(this);
  bool get closing => _closing.isNotEmpty;

  Future<bool> available() async =>
      _current && await _channel.probe<bool>('supported') == true && _current;

  Future<FlutterView?> open(String title) async {
    // Validate before encoding. GTK exposes titles as NUL-terminated strings.
    if (!_current || title.isEmpty || title.contains('\u0000')) return null;
    final id = await _channel.invokeMethod<int>('open', title);
    if (id == null) return null;

    FlutterView? find() => PlatformDispatcher.instance.views
        .where((view) => view.viewId == id)
        .firstOrNull;
    var view = find();
    if (_current && view == null) {
      final binding = WidgetsBinding.instance;
      binding.scheduleForcedFrame();
      await binding.endOfFrame;
      view = find();
    }
    if (_current && view != null && !_closing.containsKey(id)) return view;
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

  Future<void> close(int id) =>
      _closing.putIfAbsent(id, () => Future.microtask(() => _close(id)));

  Future<void> _close(int id) async {
    try {
      await _channel.invokeMethod<void>('close', id);
    } on Exception catch (_, stack) {
      // A failed cleanup must not prevent remaining views from retiring.
      reportFailure('workspace_close_failed', stack);
    } finally {
      _closing.remove(id);
      if (_current && !closing) onIdle?.call();
    }
  }

  Future<void> shutdown(Iterable<int> views) async {
    _retiring = true;
    // A removed plugin is no longer in the widget tree. A native close can
    // also be waiting for the raster thread when the user requests quit.
    final ids = {...views, ..._closing.keys};
    await Future.wait<void>(ids.map(close));
  }

  Future<void> _handle(MethodCall call) async {
    final id = call.arguments;
    if (id is! int || (call.method != 'closed' && call.method != 'detach')) {
      throw MissingPluginException();
    }
    if (call.method == 'closed') {
      onClosed(id);
      if (_current && !closing) onIdle?.call();
      return;
    }
    // Join a system-initiated close so shutdown observes native destruction.
    // Awaiting it here would deadlock the runner waiting for this frame.
    unawaited(close(id));
    onClosed(id);
    await _waitForRemoval();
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
