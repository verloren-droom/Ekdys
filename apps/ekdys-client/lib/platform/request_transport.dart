import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import '../cli_frames.dart';
import 'bundled_cli_command.dart';
import 'cli_launcher.dart';
import 'cli_process_start.dart';

typedef RequestLauncher = Future<RequestTransport?> Function(
  bool Function() current,
  void Function() disconnected,
);

/// One preview followed by either a local selection or a single binary submission.
abstract interface class RequestTransport {
  Future<Map<String, dynamic>> preview(Map<String, dynamic> control);
  Future<void> waitForSuccess();
  Future<Map<String, dynamic>> submit(List<Uint8List> blocks);
  void cancel();
  Future<void> close();
}

Future<RequestTransport?> openRequestTransport(
  String path, {
  required bool verify,
  required bool Function() current,
  required void Function() disconnected,
}) async {
  if (!current() || !isAbsolutePath(path)) return null;
  if (verify) {
    final installed = await BundledCliCommand.locate(path);
    if (installed == null || !current()) return null;
    await installed.verify('gui_runtime_unavailable');
  } else if (!await isRegularCliFile(path)) {
    return null;
  }
  if (!current()) return null;
  final child = await launchCliCommand(
    startCliProcess(path, const ['request']),
  );
  if (!current()) {
    await discardCliCommand(child);
    return null;
  }
  return _RequestProcess(child, disconnected);
}

final class _RequestProcess implements RequestTransport {
  _RequestProcess(this._child, void Function() disconnected)
    : _stderr = _child.stderr.drain<void>().catchError((Object _) {
        disconnected();
      }) {
    _child.stdin.done.ignore();
  }

  final Process _child;
  FrameReader? _reader;
  final Future<void> _stderr;
  Future<void>? _input;
  bool _stopped = false;

  @override
  Future<Map<String, dynamic>> preview(Map<String, dynamic> control) async {
    _child.stdin.add(encodeFrame(control, maxBytes: 8192));
    await _child.stdin.flush();
    if (_stopped) throw const FormatException('https_request_failed');
    return (_reader = FrameReader(_child.stdout)).read();
  }

  Future<void> _finishInput() => _input ??= _child.stdin.close();

  @override
  Future<void> waitForSuccess() async {
    final exit = await _child.exitCode;
    _stopped = true;
    if (exit != 0) throw const FormatException('https_request_failed');
  }

  @override
  Future<Map<String, dynamic>> submit(List<Uint8List> blocks) async {
    for (final block in blocks) {
      _child.stdin.add(block);
    }
    await _finishInput();
    final response = await _reader!.read();
    await waitForSuccess();
    return response;
  }

  @override
  void cancel() {
    if (_stopped) return;
    _stopped = true;
    _child.kill(ProcessSignal.sigkill);
  }

  @override
  Future<void> close() async {
    cancel();
    await (
      _finishInput().catchError((Object _) {}),
      _reader?.close() ?? _child.stdout.drain<void>(),
      _stderr,
      _child.exitCode,
    ).wait.timeout(const Duration(seconds: 2));
  }
}
