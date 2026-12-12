import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';

import '../bounded_json.dart';
import '../build_info.dart';
import '../sha256.dart';
import 'release_asset.dart';
import 'release_download.dart';
import 'update_transfer.dart';

export 'release_asset.dart';

enum UpdateStatus { idle, checking, unavailable, current, available, failed }

const _manifestName = 'latest.json';
const _maxManifestBytes = 65536;
const _maxDiscoveryBytes = 262144;
final _revision = RegExp(r'^[0-9a-f]{40}(?![\s\S])');

class ClientRelease {
  const ClientRelease(
    this.version,
    this.asset, {
    this.preview,
    this.notes,
    this.manifest,
  });
  final String version;
  final ReleaseAsset? asset;
  final ReleaseAsset? manifest;
  final int? preview;
  final String? notes;
  String get displayVersion =>
      preview == null ? version : '$version-preview.$preview';
}

String? _clientAssetName(String? target, String version) => switch (target) {
  'aarch64-apple-darwin' => 'ekdys-$version-macos-arm64.dmg',
  'x86_64-apple-darwin' => 'ekdys-$version-macos-x64.dmg',
  'aarch64-linux-android' => 'ekdys-$version-android-arm64.apk',
  'x86_64-unknown-linux-gnu' => 'ekdys-$version-linux-x64.tar.gz',
  'x86_64-pc-windows-msvc' => 'ekdys-$version-windows-x64-preview-setup.exe',
  _ => null,
};

Map<String, ReleaseAsset> _assets(Object? value, Map<String, int> limits) {
  if (value is! List || value.length > 64) {
    throw const FormatException('client_release_assets');
  }
  final selected = <String, ReleaseAsset>{};
  for (final item in value) {
    if (item is! Map<String, dynamic>) {
      throw const FormatException('client_release_asset');
    }
    final name = item['name'];
    final limit = limits[name];
    if (name is! String || limit == null) continue;
    final id = item['id'];
    final bytes = item['size'];
    final digest = item['digest'];
    if (selected.containsKey(name) ||
        id is! int ||
        id < 1 ||
        id > 9007199254740991 ||
        bytes is! int ||
        bytes < 1 ||
        bytes > limit ||
        item['state'] != 'uploaded' ||
        digest is! String ||
        !RegExp(r'^sha256:[0-9a-f]{64}$').hasMatch(digest)) {
      throw const FormatException('client_release_asset');
    }
    selected[name] = ReleaseAsset(
      id: id,
      name: name,
      bytes: bytes,
      sha256: digest.substring(7),
    );
  }
  return selected;
}

final _productVersion = RegExp(
  r'^(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}(?![\s\S])',
);

List<int> _version(String text) {
  if (!_productVersion.hasMatch(text)) {
    throw const FormatException('client_release_version');
  }
  return text.split('.').map(int.parse).toList();
}

String? _stableVersion(String tag) =>
    tag.startsWith('v') && _productVersion.hasMatch(tag.substring(1))
    ? tag.substring(1)
    : null;

String? _releaseNotes(Map<String, dynamic> release) {
  final body = release['body'];
  return body is String && body.trim().isNotEmpty ? body : null;
}

bool _newer(String candidate, String current) {
  final a = _version(candidate);
  final b = _version(current);
  for (var i = 0; i < a.length; i++) {
    if (a[i] != b[i]) return a[i] > b[i];
  }
  return false;
}

bool _available(ClientRelease candidate, String current, int? preview) =>
    _newer(candidate.version, current) ||
    (candidate.version == current &&
        preview != null &&
        (candidate.preview == null || candidate.preview! > preview));

Iterable<Map<String, dynamic>> _publishedReleases(
  String source, {
  bool includePreview = false,
}) sync* {
  final releases = jsonDecode(source);
  if (releases is! List || releases.length > 20) {
    throw const FormatException('client_releases');
  }
  for (final value in releases) {
    if (value is! Map<String, dynamic> ||
        value['draft'] is! bool ||
        value['prerelease'] is! bool ||
        value['tag_name'] is! String) {
      throw const FormatException('client_releases');
    }
    if (value['draft'] == false &&
        (includePreview || value['prerelease'] == false)) {
      yield value;
    }
  }
}

/// Public availability hints only; never authenticates or installs executables.
ClientRelease? parseClientReleases(
  String source, {
  String? target,
  bool includePreview = false,
}) {
  ClientRelease? latest;
  for (final value in _publishedReleases(
    source,
    includePreview: includePreview,
  )) {
    final tag = value['tag_name'] as String;
    final match = includePreview && value['prerelease'] == true
        ? RegExp(r'^v(.+)-preview\.([1-9][0-9]{0,9})(?![\s\S])').firstMatch(tag)
        : null;
    final version = value['prerelease'] == true
        ? (match == null ? null : _stableVersion('v${match.group(1)}'))
        : _stableVersion(tag);
    if (version == null) continue;
    final preview = match == null ? null : int.parse(match.group(2)!);
    final candidate = ClientRelease(version, null, preview: preview);
    if (latest == null ||
        _available(candidate, latest.version, latest.preview)) {
      final name = _clientAssetName(target, candidate.displayVersion);
      final linuxPreview =
          target == 'x86_64-unknown-linux-gnu' && preview == null
          ? 'ekdys-$version-linux-x64-preview.tar.gz'
          : null;
      final assets = _assets(value['assets'], {
        _manifestName: _maxManifestBytes,
        ?name: maxClientDownloadBytes,
        ?linuxPreview: maxClientDownloadBytes,
      });
      latest = ClientRelease(
        version,
        assets[name] ?? assets[linuxPreview],
        preview: preview,
        notes: _releaseNotes(value),
        manifest: assets[_manifestName],
      );
    }
  }
  return latest;
}

void validateClientManifest(ClientRelease release, String source) {
  final manifest = release.manifest;
  if (manifest == null || source.length > _maxManifestBytes) {
    throw const FormatException('client_manifest_required');
  }
  final bytes = utf8.encode(source);
  if (bytes.length != manifest.bytes ||
      sha256.convert(bytes).toString() != manifest.sha256) {
    throw const FormatException('client_manifest_integrity');
  }
  final root = decodeBoundedObject(source, maxBytes: _maxManifestBytes);
  final revision = root['flutter_revision'];
  final assets = root['assets'];
  if (!exactFields(root, {'version', 'flutter_revision', 'assets'}) ||
      root['version'] != release.displayVersion ||
      revision is! String ||
      !_revision.hasMatch(revision) ||
      assets is! List ||
      assets.isEmpty ||
      assets.length > 64) {
    throw const FormatException('client_manifest_invalid');
  }
  final entries = <String, (int, String)>{};
  for (final entry in assets) {
    if (entry
        case {
          'artifact': final String name,
          'bytes': final int size,
          'sha256': final String digest,
          'platform': final String platform,
          'source_revision': final String sourceRevision,
        }
        when name.isNotEmpty &&
            name.length <= 160 &&
            size > 0 &&
            size <= maxClientDownloadBytes &&
            isSha256Hex(digest) &&
            platform.isNotEmpty &&
            _revision.hasMatch(sourceRevision) &&
            !entries.containsKey(name)) {
      entries[name] = (size, digest);
    } else {
      throw const FormatException('client_manifest_asset_invalid');
    }
  }
  if (release.asset case final asset?
      when entries[asset.name] != (asset.bytes, asset.sha256)) {
    throw const FormatException('client_manifest_asset_mismatch');
  }
}

class ClientUpdates extends ChangeNotifier {
  ClientUpdates({
    this.fetch,
    this.fetchManifest,
    ClientUpdateTransfer? transfer,
  }) : transfer = transfer ?? ClientUpdateTransfer();
  final Future<String> Function()? fetch;
  final Future<String> Function(ReleaseAsset)? fetchManifest;
  final ClientUpdateTransfer transfer;
  UpdateStatus status = UpdateStatus.idle;
  ClientRelease? release;
  bool get busy => status == UpdateStatus.checking;
  bool get hasUpdate => release != null;

  HttpClient? _client;
  bool _disposed = false;

  Future<String> _download({ReleaseAsset? manifest}) async {
    final client = HttpClient()
      ..autoUncompress = false
      ..connectionTimeout = const Duration(seconds: 10);
    _client = client;
    final deadline = Timer(
      const Duration(seconds: 10),
      () => client.close(force: true),
    );
    try {
      final limit = manifest?.bytes ?? _maxDiscoveryBytes;
      final response = manifest == null
          ? await _requestDiscovery(client)
          : await requestReleaseAsset(client, manifest, () {
              if (_disposed) throw StateError('client_updates_closed');
            });
      if (manifest == null && response.statusCode == 404) return '[]';
      if (response.statusCode != 200 || response.contentLength > limit) {
        throw const FormatException('client_release_response');
      }
      final bytes = BytesBuilder(copy: false);
      await for (final chunk in response) {
        if (bytes.length + chunk.length > limit) {
          throw const FormatException('client_release_size');
        }
        bytes.add(chunk);
      }
      return utf8.decode(bytes.takeBytes());
    } finally {
      deadline.cancel();
      client.close(force: true);
      if (identical(_client, client)) _client = null;
    }
  }

  Future<HttpClientResponse> _requestDiscovery(HttpClient client) async {
    final request = await client.getUrl(
      Uri.https('api.github.com', '/repos/$clientRepository/releases', {
        'per_page': '20',
      }),
    );
    request.followRedirects = false;
    request.headers.set(
      HttpHeaders.acceptHeader,
      'application/vnd.github+json',
    );
    request.headers.set(HttpHeaders.userAgentHeader, 'Ekdys-client');
    request.headers.set(HttpHeaders.acceptEncodingHeader, 'identity');
    final response = await request.close();
    final encoding = response.headers.value(HttpHeaders.contentEncodingHeader);
    if (encoding != null && encoding != 'identity') {
      throw const FormatException('client_release_response');
    }
    return response;
  }

  Future<void> check(ClientBuildInfo info) async {
    if (_disposed || busy || transfer.active) return;
    status = UpdateStatus.checking;
    notifyListeners();
    try {
      final source = await (fetch?.call() ?? _download()).timeout(
        const Duration(seconds: 10),
      );
      if (_disposed) return;
      if (source.length > _maxDiscoveryBytes ||
          utf8.encode(source).length > _maxDiscoveryBytes) {
        throw const FormatException('client_release_size');
      }
      final value = parseClientReleases(
        source,
        target: info.target,
        includePreview: info.preview != null,
      );
      if (value == null) {
        release = null;
        status = UpdateStatus.unavailable;
      } else if (_available(value, info.version, info.preview)) {
        final manifest = value.manifest;
        if (manifest == null) {
          throw const FormatException('client_manifest_required');
        }
        final latest =
            await (fetchManifest?.call(manifest) ??
                    _download(manifest: manifest))
                .timeout(const Duration(seconds: 10));
        if (_disposed) return;
        validateClientManifest(value, latest);
        release = value;
        status = UpdateStatus.available;
      } else {
        release = null;
        status = UpdateStatus.current;
      }
    } catch (_) {
      if (_disposed) return;
      // A failed check cannot confirm that an earlier available release vanished.
      status = UpdateStatus.failed;
    }
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _client?.close(force: true);
    transfer.dispose();
    super.dispose();
  }
}
