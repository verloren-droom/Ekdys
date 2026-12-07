import 'dart:async';
import 'dart:io';

import 'package:crypto/crypto.dart';

import '../sha256.dart';
import 'release_asset.dart';

class _DigestSink implements Sink<Digest> {
  Digest? value;
  @override
  void add(Digest data) => value = data;
  @override
  void close() {}
}

/// The destination is always a new temporary candidate, never the install path.
Future<void> writeVerifiedDownload(
  Stream<List<int>> stream,
  File candidate,
  ReleaseAsset asset,
  void Function(int) onProgress,
) async {
  if (asset.bytes < 1 ||
      asset.bytes > maxClientDownloadBytes ||
      !isSha256Hex(asset.sha256)) {
    throw const FormatException('client_download_metadata');
  }
  // The caller owns the temporary directory. Acquire this filename before
  // opening it and clean up only the candidate created by this download.
  await candidate.create(exclusive: true);
  try {
    final output = await candidate.open(mode: FileMode.writeOnlyAppend);
    try {
      final digest = _DigestSink();
      final hash = sha256.startChunkedConversion(digest);
      var received = 0;
      await for (final chunk in stream) {
        if (received + chunk.length > asset.bytes) {
          throw const FormatException('client_download_size');
        }
        hash.add(chunk);
        await output.writeFrom(chunk);
        received += chunk.length;
        onProgress(received);
      }
      hash.close();
      if (received != asset.bytes || digest.value.toString() != asset.sha256) {
        throw const FormatException('client_download_integrity');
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

Uri githubAssetRedirect(String location) {
  final uri = Uri.parse(location);
  // Uri normalizes an explicit :443 away; check the original authority too.
  if (!location.startsWith('https://release-assets.githubusercontent.com/') ||
      uri.scheme != 'https' ||
      uri.host != 'release-assets.githubusercontent.com' ||
      uri.hasPort ||
      uri.userInfo.isNotEmpty ||
      uri.fragment.isNotEmpty ||
      location.length > 8192 ||
      uri.path.isEmpty) {
    throw const FormatException('client_download_redirect');
  }
  return uri;
}

/// A bounded download from the selected repository's asset API, with one
/// provider-specific redirect. The GitHub digest checks transport integrity;
/// it is not an independent publisher signature or permission to execute.
class ReleaseDownload {
  HttpClient? _client;
  StreamIterator<List<int>>? _body;
  Future<void>? _closingBody;
  Completer<void>? _pause;
  bool _cancelled = false;
  bool _expired = false;

  bool get cancelled => _cancelled;

  void pause() {
    if (!_cancelled && !_expired) _pause ??= Completer<void>();
  }

  void resume() {
    final pause = _pause;
    _pause = null;
    pause?.complete();
  }

  void cancel() {
    _cancelled = true;
    _interrupt();
  }

  void _interrupt() {
    resume();
    _client?.close(force: true);
    _closingBody ??= _body?.cancel();
    _closingBody?.ignore();
  }

  void _checkActive() {
    if (_expired) throw TimeoutException('client_download_timeout');
    if (_cancelled) throw StateError('client_download_cancelled');
  }

  Future<void> _waitUntilActive() async {
    var pause = _pause;
    while (pause != null) {
      await pause.future;
      pause = _pause;
    }
    _checkActive();
  }

  Stream<List<int>> _chunks(HttpClientResponse response) async* {
    final body = _body = StreamIterator(response);
    try {
      while (true) {
        await _waitUntilActive();
        if (!await body.moveNext()) break;
        await _waitUntilActive();
        yield body.current;
      }
      _checkActive();
    } finally {
      _body = null;
      await (_closingBody ?? body.cancel());
    }
  }

  Future<void> download(
    ReleaseAsset asset,
    File candidate,
    void Function(int) progress,
  ) async {
    if (_client != null || _cancelled) {
      throw StateError('client_download_closed');
    }
    final client = HttpClient()
      ..autoUncompress = false
      ..connectionTimeout = const Duration(seconds: 15);
    _client = client;
    final deadline = Timer(const Duration(minutes: 5), () {
      _expired = true;
      _interrupt();
    });
    try {
      Future<HttpClientResponse> get(Uri uri) async {
        _checkActive();
        final request = await client.getUrl(uri);
        request.followRedirects = false;
        request.headers.set(
          HttpHeaders.acceptHeader,
          'application/octet-stream',
        );
        request.headers.set(HttpHeaders.userAgentHeader, 'Ekdys-client');
        request.headers.set(HttpHeaders.acceptEncodingHeader, 'identity');
        return request.close();
      }

      var response = await get(
        Uri.https(
          'api.github.com',
          '/repos/$clientRepository/releases/assets/${asset.id}',
        ),
      );
      if (const [301, 302, 303, 307, 308].contains(response.statusCode)) {
        final redirect = response.headers.value(HttpHeaders.locationHeader);
        if (redirect == null) {
          throw const FormatException('client_download_redirect');
        }
        // Close the first body without buffering or allowing a second redirect.
        await response.listen((_) {}).cancel();
        response = await get(githubAssetRedirect(redirect));
      }
      if (response.statusCode != 200 ||
          (response.headers.value(HttpHeaders.contentEncodingHeader) != null &&
              response.headers.value(HttpHeaders.contentEncodingHeader) !=
                  'identity') ||
          (response.contentLength >= 0 &&
              response.contentLength != asset.bytes)) {
        throw const FormatException('client_download_response');
      }
      await writeVerifiedDownload(_chunks(response), candidate, asset, (bytes) {
        _checkActive();
        progress(bytes);
        _checkActive();
      });
      _checkActive();
    } finally {
      deadline.cancel();
      client.close(force: true);
      _client = null;
    }
  }
}
