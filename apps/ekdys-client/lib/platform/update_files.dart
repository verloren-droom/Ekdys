import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart' show PlatformException;
import 'package:path_provider/path_provider.dart';
import 'package:url_launcher/url_launcher.dart';

import '../updates/release_asset.dart';
import '../updates/verified_asset.dart';
import 'file_export.dart';
import 'host_channel.dart';

enum UpdateInstallResult { installed, cancelled, permissionRequired, deferred }

final class UpdateFiles {
  const UpdateFiles({
    this.temporaryDirectory = getTemporaryDirectory,
    this.save = _saveUpdateFile,
    this.openPackage = _openUpdatePackage,
    this.install = _installUpdateFile,
    this.supportsInstall = _canInstallUpdate,
  });

  final Future<Directory> Function() temporaryDirectory;
  final Future<bool> Function(File, ReleaseAsset, bool Function()) save;
  final Future<bool> Function(File) openPackage;
  final Future<UpdateInstallResult> Function(File, ReleaseAsset) install;
  final bool Function(ReleaseAsset) supportsInstall;

  Future<UpdateCandidate> create(
    ReleaseAsset asset,
    void Function() checkActive,
  ) async {
    checkActive();
    if (!RegExp(r'^ekdys-[a-z0-9.-]+$').hasMatch(asset.name)) {
      throw const FormatException('client_download_name');
    }
    final temporary = await temporaryDirectory();
    checkActive();
    final root = Directory.fromUri(temporary.uri.resolve('ekdys-updates/'));
    await root.create(recursive: true);
    checkActive();
    final directory = await root.createTemp('ekdys-update-');
    // Return ownership even if cancelled during creation so the caller can release it.
    return UpdateCandidate._(
      this,
      asset,
      File.fromUri(directory.uri.resolve(asset.name)),
    );
  }
}

/// The private path stays in the adapter, together with its handoff and cleanup.
final class UpdateCandidate {
  UpdateCandidate._(this._files, this._asset, this._file);
  final UpdateFiles _files;
  final ReleaseAsset _asset;
  final File _file;
  bool _opened = false;

  Future<void> write(
    Stream<List<int>> input,
    void Function(int) progress,
    void Function() checkActive,
  ) => writeVerifiedAsset(
    input,
    _file,
    _asset,
    progress,
    checkActive: checkActive,
  );

  Future<bool> save(bool Function() current) =>
      _files.save(_file, _asset, current);

  Future<UpdateInstallResult> install() => _files.install(_file, _asset);

  Future<bool> open(bool Function() current) async {
    await verifiedAssetBytes(
      _readUpdateCandidate(_file, current),
      _asset,
    ).drain<void>();
    if (!current()) return false;
    return _opened = await _files.openPackage(_file);
  }

  Future<void> release() async {
    // An external application can still be extracting the archive after exit.
    if (_opened) return;
    try {
      await _file.parent.delete(recursive: true);
    } on PathNotFoundException {
      // The cache may already have been evicted.
    }
  }
}

bool _canInstallUpdate(ReleaseAsset asset) =>
    Platform.isAndroid && asset.name.endsWith('-android-arm64.apk');

Future<bool> _openUpdatePackage(File file) async {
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

Future<UpdateInstallResult> _installUpdateFile(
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

Future<bool> _saveUpdateFile(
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
      _readUpdateCandidate(source, current),
      staged,
      asset,
      (_) {},
      checkActive: () {
        if (!current()) throw StateError('client_download_cancelled');
      },
    );
    return true;
  });
}

Stream<List<int>> _readUpdateCandidate(
  File file,
  bool Function() current,
) async* {
  try {
    if (await FileSystemEntity.type(file.path, followLinks: false) !=
        FileSystemEntityType.file) {
      throw const UpdateIntegrityException();
    }
    await for (final chunk in file.openRead()) {
      if (!current()) throw StateError('client_download_cancelled');
      yield chunk;
    }
  } on FileSystemException {
    throw const UpdateIntegrityException();
  }
}

/// The caller owns the private directory. Never overwrite an existing candidate.
Future<void> writeVerifiedAsset(
  Stream<List<int>> input,
  File candidate,
  ReleaseAsset asset,
  void Function(int) onProgress, {
  void Function()? checkActive,
}) async {
  checkActive?.call();
  await candidate.create(exclusive: true);
  try {
    checkActive?.call();
    final output = await candidate.open(mode: FileMode.writeOnlyAppend);
    try {
      var received = 0;
      await for (final chunk in verifiedAssetBytes(input, asset)) {
        checkActive?.call();
        await output.writeFrom(chunk);
        checkActive?.call();
        received += chunk.length;
        onProgress(received);
      }
      checkActive?.call();
      await output.flush();
    } finally {
      await output.close();
    }
  } catch (_) {
    await candidate.delete();
    rethrow;
  }
}
