import 'dart:convert';
import 'dart:ffi';

import 'package:flutter/services.dart';

class ClientBuildInfo {
  const ClientBuildInfo({
    required this.version,
    this.target,
    this.cli,
    this.preview,
  });
  final String version;
  final String? target;
  final CliBuildInfo? cli;
  final int? preview;

  static Future<ClientBuildInfo> load() async {
    final source = await rootBundle.loadString('assets/build-info.json');
    final value = jsonDecode(source) as Map<String, dynamic>;
    final client = value['client'] as Map<String, dynamic>;
    final cli = value['cli'] as Map<String, dynamic>?;
    // A local Flutter build can reuse assets generated for a different platform.
    final installedTarget = switch (Abi.current()) {
      Abi.macosArm64 => 'aarch64-apple-darwin',
      Abi.macosX64 => 'x86_64-apple-darwin',
      Abi.androidArm64 => 'aarch64-linux-android',
      Abi.linuxX64 => 'x86_64-unknown-linux-gnu',
      Abi.linuxArm64 => 'aarch64-unknown-linux-gnu',
      Abi.windowsX64 => 'x86_64-pc-windows-msvc',
      Abi.iosArm64 => 'aarch64-apple-ios',
      _ => null,
    };
    final target = client['target'] == installedTarget ? installedTarget : null;
    return ClientBuildInfo(
      version: client['version'] as String,
      preview: client['preview'] as int?,
      target: target,
      cli: cli == null || target == null || cli['target'] != target
          ? null
          : CliBuildInfo(
              version: cli['version'] as String,
              target: cli['target'] as String,
              flavor: cli['flavor'] as String,
              sha256: Map.unmodifiable(
                (cli['sha256'] as Map).cast<String, String>(),
              ),
            ),
    );
  }
}

final class CliBuildInfo {
  const CliBuildInfo({
    required this.version,
    required this.target,
    required this.flavor,
    required this.sha256,
  });

  final String version;
  final String target;
  final String flavor;
  final Map<String, String> sha256;
}
