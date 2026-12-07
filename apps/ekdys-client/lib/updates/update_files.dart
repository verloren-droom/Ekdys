import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

import 'release_asset.dart';

const _client = MethodChannel('app.ekdys/client');

enum UpdateInstallResult { installed, cancelled, permissionRequired, deferred }

bool canInstallUpdate(ReleaseAsset asset) =>
    Platform.isAndroid && asset.name.endsWith('-android-arm64.apk');

Future<bool> openUpdatePackage(File file) async {
  if (!file.path.endsWith('.dmg') && !file.path.endsWith('.tar.gz')) {
    return false;
  }
  return launchUrl(file.uri, mode: LaunchMode.externalApplication);
}

Future<UpdateInstallResult> installUpdateFile(File file) async {
  final result = await _client.invokeMethod<String>('installUpdate', {
    'path': file.path,
  });
  return switch (result) {
    'installed' => UpdateInstallResult.installed,
    'cancelled' => UpdateInstallResult.cancelled,
    'permission_required' => UpdateInstallResult.permissionRequired,
    'deferred' => UpdateInstallResult.deferred,
    _ => throw StateError('client_update_install'),
  };
}

/// System-mediated export of a fully downloaded and verified public package.
Future<String?> saveUpdateFile(File file) async {
  if (Platform.isAndroid) {
    return _client.invokeMethod<String>('saveUpdate', {'path': file.path});
  }
  if (Platform.isIOS) throw UnsupportedError('client_update_platform');
  final name = file.uri.pathSegments.last;
  final location = await getSaveLocation(suggestedName: name);
  if (location == null) return null;
  await XFile(file.path).saveTo(location.path);
  return location.path;
}
