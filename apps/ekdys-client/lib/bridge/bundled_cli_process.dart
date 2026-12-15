import 'dart:async';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/services.dart';

enum PluginRuntimeCustody { none, owned, resumable }

/// Public GUI frames use the normal CLI protocol. The platform retains the
/// separate custody socket and never passes its secrets to the Dart engine.
class BundledCliProcess implements Process {
  BundledCliProcess._(this.pid, {this.resume, this._nativeLifecycle = false});

  static const _channel = MethodChannel('app.ekdys/plugin-runtime');
  static BundledCliProcess? _observed;
  final bool _nativeLifecycle;
  late final _exited = Completer<int>();
  final (int, Map<String, dynamic>)? resume;

  static Future<(String, PluginRuntimeCustody)?> launchInfo() async {
    try {
      return switch (await _channel.invokeMethod<Object>('launchInfo')) {
        [final String path, 'owned'] when File(path).isAbsolute => (
          path,
          PluginRuntimeCustody.owned,
        ),
        [final String path, 'resumable'] when File(path).isAbsolute => (
          path,
          PluginRuntimeCustody.resumable,
        ),
        _ => throw const FormatException('gui_runtime_unavailable'),
      };
    } on MissingPluginException {
      return null;
    }
  }

  static Future<Process> start(String? library) async {
    final pid = await _channel.invokeMethod<int>(
      library == null ? 'startPreview' : 'start',
      library,
    );
    if (pid == null || pid <= 0) throw StateError('gui_runtime_unavailable');
    return BundledCliProcess._(pid);
  }

  static Future<BundledCliProcess> attach(String library) async {
    _channel.setMethodCallHandler(_handle);
    final result = await _channel.invokeMethod<Object>('attach', library);
    return switch (result) {
      [final int pid] when pid > 0 => BundledCliProcess._(
        pid,
        nativeLifecycle: true,
      ),
      [final int pid, final int sequence, final Map hello] when pid > 0 =>
        BundledCliProcess._(
          pid,
          resume: (sequence, hello.cast<String, dynamic>()),
          nativeLifecycle: true,
        ),
      _ => throw StateError('gui_runtime_unavailable'),
    };
  }

  static Future<void> _handle(MethodCall call) async {
    if (call
        case MethodCall(
          method: 'exited',
          arguments: [final int pid, final int status],
        )
        when _observed?.pid == pid) {
      _observed!._completeExit(status);
    }
  }

  void _completeExit(int code) {
    releaseExitObserver();
    if (!_exited.isCompleted) _exited.complete(code);
  }

  void releaseExitObserver() {
    if (identical(_observed, this)) _observed = null;
  }

  Future<int> _watchExit() async {
    _observed = this;
    try {
      final code = await _call<int>('watchExit');
      if (code != null) _completeExit(code);
      return await _exited.future;
    } finally {
      releaseExitObserver();
    }
  }

  Future<bool> park(int sequence, Map<String, Object> hello) async =>
      await _call<bool>('park', [sequence, hello]) == true;

  @override
  final int pid;
  Future<T?> _call<T>(String method, [Object? value]) =>
      _channel.invokeMethod<T>(method, [pid, value]);

  @override
  late final IOSink stdin = IOSink(_Input(this));
  @override
  late final Stream<List<int>> stdout = _output();
  @override
  Stream<List<int>> get stderr => const Stream.empty();
  @override
  late final Future<int> exitCode = _nativeLifecycle
      ? _watchExit()
      : _call<int>('wait').then((code) => code ?? -1);

  Stream<List<int>> _output() async* {
    while (true) {
      final bytes = await _call<Uint8List>('read');
      if (bytes == null || bytes.isEmpty) return;
      yield bytes;
    }
  }

  @override
  bool kill([ProcessSignal signal = ProcessSignal.sigterm]) {
    unawaited(
      _call<void>(
        'stop',
        signal == ProcessSignal.sigkill,
      ).catchError((Object _) {}),
    );
    return true;
  }
}

class _Input implements StreamConsumer<List<int>> {
  const _Input(this.process);
  final BundledCliProcess process;
  static const _writeBytes = 256 * 1024;

  @override
  Future<void> addStream(Stream<List<int>> stream) async {
    await for (final chunk in stream) {
      for (var start = 0; start < chunk.length; start += _writeBytes) {
        final end = math.min(start + _writeBytes, chunk.length);
        final bytes = chunk is Uint8List
            ? Uint8List.sublistView(chunk, start, end)
            : (Uint8List(end - start)..setRange(0, end - start, chunk, start));
        await process._call<void>('write', bytes);
      }
    }
  }

  @override
  Future<void> close() => process._call<void>('finishInput');
}
