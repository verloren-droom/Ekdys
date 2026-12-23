import 'dart:io';

import 'package:flutter/services.dart';

import 'bundled_cli_process.dart';

/// Only the launcher supplied by the installed runner can start a protected
/// session. Missing native support never grants permission to launch directly.
enum CliLauncher {
  unavailable,
  direct,
  owned,
  resumable;

  static CliLauncher forSystem(String system, {required bool preview}) =>
      switch (system) {
        'linux' => direct,
        'macos' => preview ? direct : resumable,
        'windows' => owned,
        'android' when !preview => owned,
        _ => unavailable,
      };

  static bool get supportsPreview =>
      forSystem(Platform.operatingSystem, preview: true) != unavailable;

  static Future<({String? executable, CliLauncher launcher})> discover({
    bool preview = false,
  }) async {
    final launcher = forSystem(Platform.operatingSystem, preview: preview);
    return (executable: await launcher.locate(), launcher: launcher);
  }

  Future<String?> locate({Directory? directory}) async {
    if (this == unavailable) return null;
    try {
      if (this == direct) {
        return await locateSiblingCli(directory);
      }
      final result = await runtimeChannel.invokeMethod<Object>('launchInfo');
      if (result case [final String path, final String mode]
          when mode == name && isAbsolutePath(path)) {
        return path;
      }
    } on PlatformException {
      return null;
    } on MissingPluginException {
      return null;
    } on FileSystemException {
      return null;
    }
    return null;
  }

  bool get usesKeychain => this == resumable && Platform.isMacOS;

  Future<BundledCliProcess>? launch(
    String executable, {
    required String? library,
    required bool preview,
  }) => switch ((this, preview, library)) {
    (direct, false, _) || (direct, true, null) => BundledCliProcess.direct(
      executable,
      [preview ? 'gui-preview' : 'gui', ?library],
    ),
    (owned, true, null) => BundledCliProcess.start(null),
    (owned, false, final String root) => BundledCliProcess.start(root),
    (resumable, false, final String root) => BundledCliProcess.attach(root),
    _ => null,
  };
}

bool isAbsolutePath(String path) => File(path).isAbsolute;

Future<String?> locateSiblingCli([Directory? directory]) async {
  final root = directory ?? File(Platform.resolvedExecutable).parent;
  final name = Platform.isWindows ? 'ekdys-cli.exe' : 'ekdys-cli';
  final path = File.fromUri(root.uri.resolve(name)).path;
  return await FileSystemEntity.type(path, followLinks: false) ==
          FileSystemEntityType.file
      ? path
      : null;
}
