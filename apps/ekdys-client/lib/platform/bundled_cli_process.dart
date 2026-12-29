import '../plugin_package.dart' show pluginTransferBytes;

import 'dart:async';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/services.dart';

import '../cli_error.dart';
import 'cli_process_start.dart';

const runtimeChannel = MethodChannel('app.ekdys/plugin-runtime');

/// The pid identifies an OS process for diagnostics. Each native attachment
/// has a separate identity, even when reattaching to the same running CLI.
final class BundledCliProcess {
  BundledCliProcess._native(
    this.pid,
    this._lease,
    this._resumable, {
    this.resume,
  }) : _direct = null;

  BundledCliProcess._local(Process process)
    : _direct = process,
      pid = process.pid,
      _lease = null,
      _resumable = false,
      resume = null;

  final int pid;
  final int? _lease;
  final bool _resumable;
  final Process? _direct;
  final (int, Map<String, dynamic>)? resume;

  static Future<BundledCliProcess> direct(
    String path,
    List<String> arguments,
  ) async => BundledCliProcess._local(await startCliProcess(path, arguments));

  static Future<BundledCliProcess> start(String? library) =>
      _open(library == null ? 'startPreview' : 'start', library);

  static Future<BundledCliProcess> attach(String library) =>
      _open('attach', library);

  static Future<BundledCliProcess> _open(String method, String? library) async {
    final Object? result;
    try {
      result = await runtimeChannel.invokeMethod<Object>(method, library);
    } on PlatformException catch (failure) {
      if (failure.code == 'gui_permission_state_unavailable') {
        throw const CliOperationError('gui_permission_state_unavailable');
      }
      throw const CliOperationError('gui_connection_failed');
    }
    return switch (result) {
      [final int pid, final int lease] when pid > 0 && lease > 0 =>
        BundledCliProcess._native(pid, lease, method == 'attach'),
      [final int pid, final int lease, final int sequence, final Map hello]
          when method == 'attach' && pid > 0 && lease > 0 =>
        BundledCliProcess._native(
          pid,
          lease,
          true,
          resume: (sequence, hello.cast<String, dynamic>()),
        ),
      _ => throw StateError('gui_runtime_unavailable'),
    };
  }

  Future<T?> _call<T>(String method, [Object? value]) =>
      runtimeChannel.invokeMethod<T>(method, [_lease!, value]);

  Future<bool> park(int sequence, Map<String, Object> hello) async =>
      await _call<bool>('park', [sequence, hello]) == true;

  late final IOSink stdin = _direct?.stdin ?? IOSink(_Input(this));
  late final Stream<List<int>> stdout = _direct?.stdout ?? _output();
  Stream<List<int>> get stderr => _direct?.stderr ?? const Stream.empty();

  /// A native wait belongs to this attachment. A handoff ends that wait
  /// without claiming that the process itself has exited.
  late final Future<int?> completion = _direct?.exitCode ?? _wait();
  late final Future<int> stopped = _waitForExit();

  Future<int?> _wait() async {
    final status = await _call<int>('wait');
    if (status == null && !_resumable) throw StateError('gui_cleanup_failed');
    return status;
  }

  Future<int> _waitForExit() async {
    final status = await completion;
    if (status != null) return status;
    // Close can race with an already submitted handoff. finishInput revokes
    // the checkpoint, so wait for the actual exit of this same attachment.
    return await _call<int>('wait') ?? (throw StateError('gui_cleanup_failed'));
  }

  Stream<List<int>> _output() async* {
    while (true) {
      final bytes = await _call<Uint8List>('read');
      if (bytes == null || bytes.isEmpty) return;
      yield bytes;
    }
  }

  void stop({bool force = false}) {
    if (_direct case final process?) {
      process.kill(force ? ProcessSignal.sigkill : ProcessSignal.sigterm);
    } else {
      _call<void>('stop', force).ignore();
    }
  }
}

class _Input implements StreamConsumer<List<int>> {
  const _Input(this.process);
  final BundledCliProcess process;
  static const _writeBytes = pluginTransferBytes;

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
