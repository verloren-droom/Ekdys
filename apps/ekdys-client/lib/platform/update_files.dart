import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart' show PlatformException;
import 'package:url_launcher/url_launcher.dart';

import '../updates/release_asset.dart';
import '../updates/verified_asset.dart';
import 'file_export.dart';
import 'host_channel.dart';

enum UpdateInstallResult { installed, cancelled, permissionRequired, deferred }

bool canInstallUpdate(ReleaseAsset asset) =>
    Platform.isAndroid && asset.name.endsWith('-android-arm64.apk');

Future<bool> openUpdatePackage(File file) async {
  if (!file.path.endsWith('.dmg') && !file.path.endsWith('.tar.gz')) {
    return false;
  }
  return launchUrl(file.uri, mode: LaunchMode.externalApplication);
}

Future<T?> _handoff<T>(String method, File file, ReleaseAsset asset) async {
  try {
    return await clientChannel.invokeMethod<T>(method, {
      'path': file.path,
      'bytes': asset.bytes,
      'sha256': asset.sha256,
    });
  } on PlatformException catch (failure) {
    if (failure.code == 'update_integrity') {
      throw const UpdateIntegrityException();
    }
    rethrow;
  }
}

Future<UpdateInstallResult> installUpdateFile(
  File file,
  ReleaseAsset asset,
) async {
  final result = await _handoff<String>('installUpdate', file, asset);
  return switch (result) {
    'installed' => UpdateInstallResult.installed,
    'cancelled' => UpdateInstallResult.cancelled,
    'permission_required' => UpdateInstallResult.permissionRequired,
    'deferred' => UpdateInstallResult.deferred,
    _ => throw StateError('client_update_install'),
  };
}

Future<bool> saveUpdateFile(
  File file,
  ReleaseAsset asset,
  bool Function() current,
) async {
  if (!current()) return false;
  if (Platform.isAndroid) {
    return await _handoff<bool>('saveUpdate', file, asset) == true;
  }
  if (Platform.isIOS) throw UnsupportedError('client_update_platform');
  final location = await getSaveLocation(suggestedName: asset.name);
  if (location == null || !current()) return false;
  return exportUpdateFile(file, File(location.path), asset, current);
}

Future<bool> exportUpdateFile(
  File source,
  File destination,
  ReleaseAsset asset,
  bool Function() current,
) async {
  if (!current()) return false;
  // Finishing the transfer removes the candidate directory, including children.
  final String temporary;
  try {
    temporary = await source.parent.resolveSymbolicLinks();
  } on FileSystemException {
    throw const UpdateIntegrityException();
  }
  // File identity also covers links and different spellings on a
  // case-insensitive volume, independent of the host operating system.
  var directory = Directory(await destination.parent.resolveSymbolicLinks());
  while (true) {
    if (!current()) return false;
    if (await FileSystemEntity.identical(directory.path, temporary)) {
      throw const FileSystemException('client_update_temporary_destination');
    }
    final parent = directory.parent;
    if (parent.path == directory.path) break;
    directory = parent;
  }
  return stageSelectedFile(destination, current, (staged) async {
    await writeVerifiedAsset(
      readUpdateCandidate(source, current),
      staged,
      asset,
      (_) {},
    );
    return true;
  });
}
