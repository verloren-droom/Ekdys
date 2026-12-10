import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart' show FlutterError, FlutterErrorDetails;

import '../build_info.dart';
import '../sha256.dart';

typedef CliCommandResult = (int, Uint8List, Uint8List);

// Dart's Windows launcher needs a nonempty environment to build a
// double-NUL-terminated block. Give direct CLI launches an explicit locale.
const bundledCliEnvironment = {'LANG': 'en_US.UTF-8'};

final class CliCommandCancellation {
  Process? _child;
  bool _cancelled = false;
  bool get cancelled => _cancelled;

  void cancel() {
    _cancelled = true;
    _child?.kill(ProcessSignal.sigkill);
  }
}

/// Identity from this installation's build receipt for public CLI commands.
final class BundledCliCommand {
  const BundledCliCommand._(this._executable, this._expected);

  static const _identityTimeout = Duration(seconds: 5);
  static const _maxExecutableBytes = 32 * 1024 * 1024;
  final File _executable;
  final String _expected;

  static Future<BundledCliCommand?> locate(String installedPath) async {
    final executable = File(installedPath);
    if (!executable.isAbsolute) return null;
    try {
      final info = await ClientBuildInfo.load().timeout(_identityTimeout);
      final expected = info.cli?.sha256['ekdys-cli'];
      if (expected != null &&
          isSha256Hex(expected) &&
          await _ordinaryFile(installedPath)) {
        return BundledCliCommand._(executable, expected);
      }
    } on Exception {
      return null;
    }
    return null;
  }

  static Future<bool> _ordinaryFile(String path) async =>
      await FileSystemEntity.type(
        path,
        followLinks: false,
      ).timeout(_identityTimeout) ==
      FileSystemEntityType.file;

  Future<CliCommandResult> run(
    List<String> arguments, {
    Uint8List? input,
    CliCommandCancellation? cancellation,
    required Duration timeout,
    required int maxOutputBytes,
    required String unavailable,
    required String failed,
  }) async {
    if (cancellation?.cancelled == true) throw FormatException(failed);
    await verify(unavailable);
    return _runCliCommand(
      _executable,
      arguments,
      input: input,
      cancellation: cancellation,
      timeout: timeout,
      maxOutputBytes: maxOutputBytes,
      failed: failed,
    );
  }

  Future<void> verify(String unavailable) async {
    try {
      if (!await _ordinaryFile(_executable.path)) {
        throw FormatException(unavailable);
      }
      final size = await _executable.length().timeout(_identityTimeout);
      if (size < 1 || size > _maxExecutableBytes) {
        throw FormatException(unavailable);
      }
      final measured = await sha256
          .bind(_executable.openRead(0, size + 1))
          .single
          .timeout(_identityTimeout);
      if (measured.toString() != _expected) {
        throw FormatException(unavailable);
      }
    } on Exception {
      throw FormatException(unavailable);
    }
  }
}

Future<CliCommandResult> _runCliCommand(
  File executable,
  List<String> arguments, {
  Uint8List? input,
  CliCommandCancellation? cancellation,
  required Duration timeout,
  required int maxOutputBytes,
  required String failed,
}) async {
  if (cancellation?.cancelled == true) throw FormatException(failed);
  final launch = Process.start(
    executable.path,
    arguments,
    workingDirectory: executable.parent.path,
    includeParentEnvironment: false,
    environment: bundledCliEnvironment,
  );
  final Process child;
  try {
    child = await launch.timeout(const Duration(seconds: 3));
  } on ProcessException {
    throw FormatException(failed);
  } on TimeoutException {
    // A start that returns after its deadline still belongs to this caller.
    unawaited(
      launch
          .then<void>(
            (late) async {
              late.kill(ProcessSignal.sigkill);
              late.stdin.done.ignore();
              await (
                late.stdin.close().catchError((Object _) {}),
                late.exitCode,
                late.stdout.drain<void>(),
                late.stderr.drain<void>(),
              ).wait.timeout(const Duration(seconds: 2));
            },
            onError: (Object _) {
              // A failed launch produced no child to collect.
            },
          )
          .onError((Object _, StackTrace _) {
            FlutterError.reportError(
              FlutterErrorDetails(exception: StateError('cli_cleanup_failed')),
            );
          }),
    );
    throw FormatException(failed);
  }
  final stdout = StreamIterator<List<int>>(child.stdout);
  final stderr = StreamIterator<List<int>>(child.stderr);
  cancellation?._child = child;
  child.stdin.done.ignore();
  Future<void> send() async {
    if (input != null && cancellation?.cancelled != true) {
      child.stdin.add(input);
    }
    await child.stdin.close();
  }

  try {
    if (cancellation?.cancelled == true) child.kill(ProcessSignal.sigkill);
    late int exitCode;
    late Uint8List output;
    late Uint8List diagnostic;
    await Future.wait<void>([
      child.exitCode.then((code) {
        exitCode = code;
      }),
      _readOutput(stdout, maxOutputBytes, failed).then((bytes) {
        output = bytes;
      }),
      _readOutput(stderr, maxOutputBytes, failed).then((bytes) {
        diagnostic = bytes;
      }),
      send(),
    ], eagerError: true).timeout(timeout);
    if (cancellation?.cancelled == true) throw FormatException(failed);
    return (exitCode, output, diagnostic);
  } catch (_) {
    child.kill(ProcessSignal.sigkill);
    await (
      stdout.cancel(),
      stderr.cancel(),
      child.exitCode,
    ).wait.timeout(const Duration(seconds: 2));
    throw FormatException(failed);
  } finally {
    cancellation?._child = null;
  }
}

Future<Uint8List> _readOutput(
  StreamIterator<List<int>> stream,
  int limit,
  String failed,
) async {
  final bytes = BytesBuilder(copy: false);
  while (await stream.moveNext()) {
    final chunk = stream.current;
    if (chunk.length > limit - bytes.length) throw FormatException(failed);
    bytes.add(chunk);
  }
  return bytes.takeBytes();
}
