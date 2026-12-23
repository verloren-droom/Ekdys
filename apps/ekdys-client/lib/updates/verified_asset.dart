import 'dart:io';

import '../sha256.dart';
import 'release_asset.dart';

/// Losing the verified source invalidates it. A destination error allows retry.
final class UpdateIntegrityException extends FormatException {
  const UpdateIntegrityException([super.message = 'client_download_integrity']);
}

Stream<List<int>> readUpdateCandidate(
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

/// Chunks are provisional until the entire stream has passed verification.
Stream<List<int>> verifiedAssetBytes(
  Stream<List<int>> input,
  ReleaseAsset asset,
) async* {
  if (asset.bytes < 1 ||
      asset.bytes > maxClientDownloadBytes ||
      !isSha256Hex(asset.sha256)) {
    throw const UpdateIntegrityException('client_download_metadata');
  }
  final hash = Sha256Accumulator();
  var received = 0;
  await for (final chunk in input) {
    received += chunk.length;
    if (received > asset.bytes) {
      throw const UpdateIntegrityException('client_download_size');
    }
    hash.add(chunk);
    yield chunk;
  }
  if (received != asset.bytes || hash.finish() != asset.sha256) {
    throw const UpdateIntegrityException();
  }
}

/// The caller owns the private directory. Never overwrite an existing candidate.
Future<void> writeVerifiedAsset(
  Stream<List<int>> input,
  File candidate,
  ReleaseAsset asset,
  void Function(int) onProgress,
) async {
  await candidate.create(exclusive: true);
  try {
    final output = await candidate.open(mode: FileMode.writeOnlyAppend);
    try {
      var received = 0;
      await for (final chunk in verifiedAssetBytes(input, asset)) {
        await output.writeFrom(chunk);
        received += chunk.length;
        onProgress(received);
      }
      await output.flush();
    } finally {
      await output.close();
    }
  } catch (_) {
    await candidate.delete();
    rethrow;
  }
}
