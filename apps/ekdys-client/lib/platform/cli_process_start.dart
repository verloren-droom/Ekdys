import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart' show FlutterError, FlutterErrorDetails;

const cliIdentityTimeout = Duration(seconds: 5);

Future<bool> isRegularCliFile(String path) async =>
    await FileSystemEntity.type(path, followLinks: false).timeout(
      cliIdentityTimeout,
      onTimeout: () => FileSystemEntityType.notFound,
    ) ==
    FileSystemEntityType.file;

/// Don't inherit the caller's environment. The Windows launcher requires a
/// nonempty environment block even for a direct launch.
Future<Process> startCliProcess(String executable, List<String> arguments) =>
    Process.start(
      executable,
      arguments,
      workingDirectory: File(executable).parent.path,
      includeParentEnvironment: false,
      environment: {
        'LANG': 'en_US.UTF-8',
        if (Platform.isWindows)
          'TEMP': Directory.systemTemp.path
        else
          'TMPDIR': Directory.systemTemp.path,
      },
    );

/// All observers, including close(), wait on the same bounded future. A child
/// returned after the deadline belongs only to the original launch.
Future<T> awaitCliLaunch<T>(
  Future<T> launch,
  Future<void> Function(T) discard,
) {
  const timeout = Duration(seconds: 3);
  return launch.timeout(
    timeout,
    onTimeout: () {
      unawaited(
        launch
            .then<void>(
              discard,
              onError: (Object _) {
                // A failed launch acquired no child.
              },
            )
            .onError((Object _, StackTrace _) {
              FlutterError.reportError(
                FlutterErrorDetails(
                  exception: StateError('cli_cleanup_failed'),
                ),
              );
            }),
      );
      throw TimeoutException('cli_start_timeout', timeout);
    },
  );
}

Future<Process> launchCliCommand(Future<Process> launch) =>
    awaitCliLaunch(launch, discardCliCommand);

Future<void> discardCliCommand(Process child) async {
  child.kill(ProcessSignal.sigkill);
  child.stdin.done.ignore();
  await (
    child.stdin.close().catchError((Object _) {}),
    child.exitCode,
    child.stdout.drain<void>(),
    child.stderr.drain<void>(),
  ).wait.timeout(const Duration(seconds: 2));
}
