import '../sha256.dart';
import 'release_asset.dart';

/// Losing the verified source invalidates it. A destination error allows retry.
final class UpdateIntegrityException extends FormatException {
  const UpdateIntegrityException([super.message = 'client_download_integrity']);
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
