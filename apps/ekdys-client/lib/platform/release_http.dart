import 'dart:async';
import 'dart:io';

import '../repository.dart';
import '../updates/release_asset.dart';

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

/// One discovery document or asset. The caller owns the overall deadline.
final class ReleaseHttp {
  ReleaseHttp({required Duration connectionTimeout})
    : _client = HttpClient()
        ..autoUncompress = false
        ..connectionTimeout = connectionTimeout;

  final HttpClient _client;
  StreamIterator<List<int>>? _body;
  Future<void>? _closing;

  void _checkOpen() {
    if (_closing != null) throw StateError('client_updates_closed');
  }

  Future<HttpClientResponse> _get(Uri uri, String accept) async {
    _checkOpen();
    final request = await _client.getUrl(uri);
    if (_closing != null) {
      // getUrl can finish after the client was closed. close() would send it.
      request.done.ignore();
      request.abort();
      throw StateError('client_updates_closed');
    }
    request.followRedirects = false;
    request.headers.set(HttpHeaders.acceptHeader, accept);
    request.headers.set(HttpHeaders.userAgentHeader, 'Ekdys-client');
    request.headers.set(HttpHeaders.acceptEncodingHeader, 'identity');
    final response = await request.close();
    _checkOpen();
    final encoding = response.headers.value(HttpHeaders.contentEncodingHeader);
    if (encoding != null && encoding != 'identity') {
      throw const FormatException('client_release_response');
    }
    return response;
  }

  StreamIterator<List<int>> _read(HttpClientResponse response) {
    _checkOpen();
    return _body = StreamIterator(response);
  }

  Future<StreamIterator<List<int>>?> discovery(int limit) async {
    final response = await _get(
      Uri.https('api.github.com', '/repos/$clientRepository/releases', {
        'per_page': '20',
      }),
      'application/vnd.github+json',
    );
    if (response.statusCode == 404) return null;
    if (response.statusCode != 200 || response.contentLength > limit) {
      throw const FormatException('client_release_response');
    }
    return _read(response);
  }

  Future<StreamIterator<List<int>>> asset(ReleaseAsset asset) async {
    const accept = 'application/octet-stream';
    var response = await _get(
      Uri.https(
        'api.github.com',
        '/repos/$clientRepository/releases/assets/${asset.id}',
      ),
      accept,
    );
    if (const [301, 302, 303, 307, 308].contains(response.statusCode)) {
      final redirect = response.headers.value(HttpHeaders.locationHeader);
      if (redirect == null) {
        throw const FormatException('client_download_redirect');
      }
      await response.listen((_) {}).cancel();
      response = await _get(githubAssetRedirect(redirect), accept);
    }
    if (response.statusCode != 200 ||
        (response.contentLength >= 0 &&
            response.contentLength != asset.bytes)) {
      throw const FormatException('client_download_response');
    }
    return _read(response);
  }

  Future<void> close() => _closing ??= _close();

  Future<void> _close() {
    _client.close(force: true);
    return _body?.cancel() ?? Future.value();
  }
}
