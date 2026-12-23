import 'dart:ffi';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:path_provider/path_provider.dart';

import '../build_info.dart';
import 'theme_asset_store.dart';

Future<ClientBuildInfo> loadClientBuildInfo() async {
  final source = await rootBundle.loadString('assets/build-info.json');
  // Local builds can reuse metadata generated for a different device.
  final target = switch (Abi.current()) {
    Abi.macosArm64 => 'aarch64-apple-darwin',
    Abi.macosX64 => 'x86_64-apple-darwin',
    Abi.androidArm64 => 'aarch64-linux-android',
    Abi.linuxX64 => 'x86_64-unknown-linux-gnu',
    Abi.linuxArm64 => 'aarch64-unknown-linux-gnu',
    Abi.windowsX64 => 'x86_64-pc-windows-msvc',
    Abi.iosArm64 => 'aarch64-apple-ios',
    _ => null,
  };
  return ClientBuildInfo.parse(source, target);
}

final class ClientDirectories {
  const ClientDirectories(this._support);
  final Directory _support;

  static Future<ClientDirectories?> locate() async {
    try {
      return ClientDirectories(await getApplicationSupportDirectory());
    } on Exception {
      // Text-only themes and settings are still available.
      return null;
    }
  }

  ThemeAssetStore get themeAssets => ThemeAssetStore(
    Directory.fromUri(_support.uri.resolve('appearance/catalog/assets/')),
  );

  Future<String?> preparePluginLibrary() async {
    try {
      await _support.create(recursive: true);
      return Directory.fromUri(_support.uri.resolve('plugin-library')).path;
    } on FileSystemException {
      return null;
    }
  }
}
