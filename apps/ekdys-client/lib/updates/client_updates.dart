import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/foundation.dart';

import '../build_info.dart';

const clientRepository = 'verloren-droom/Ekdys';

enum UpdateStatus { idle, checking, unavailable, current, available, failed }

class ClientRelease {
  const ClientRelease(this.version, this.asset, {this.preview, this.notes});
  final String version;
  final ReleaseAsset? asset;
  final int? preview;
  final String? notes;
  String get displayVersion =>
      preview == null ? version : '$version-preview.$preview';
}

const maxClientDownloadBytes = 128 * 1024 * 1024;

class ReleaseAsset {
  const ReleaseAsset({
    required this.id,
    required this.name,
    required this.bytes,
    required this.sha256,
  });
  final int id;
  final String name;
  final int bytes;
  final String sha256;
}

String? clientAssetName(String? target) => switch (target) {
  'aarch64-apple-darwin' => 'Ekdys-macos-arm64.zip',
  'x86_64-apple-darwin' => 'Ekdys-macos-x64.zip',
  'aarch64-linux-android' => 'Ekdys-android-arm64.apk',
  'x86_64-unknown-linux-gnu' => 'Ekdys-linux-x64.tar.gz',
  _ => null,
};

String _versionedAssetName(String name, String version) => name
    .replaceFirst('Ekdys-', 'Ekdys-$version-')
    .replaceFirst('-preview.zip', '.zip');

List<String> _clientAssetNames(String? name, String version) {
  if (name == null) return const [];
  final versioned = _versionedAssetName(name, version);
  return [versioned.toLowerCase(), versioned, name];
}

ReleaseAsset? _selectClientAsset(
  Map<String, ReleaseAsset> assets,
  List<String> names,
) {
  for (final name in names) {
    final asset = assets[name];
    if (asset != null) return asset;
  }
  return null;
}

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
      final name = preview != null && target == 'x86_64-pc-windows-msvc'
          ? 'Ekdys-windows-x64-preview.zip'
          : clientAssetName(target);
      final names = _clientAssetNames(name, candidate.displayVersion);
      final assets = _assets(value['assets'], {
        for (final name in names) name: maxClientDownloadBytes,
      });
      latest = ClientRelease(
        version,
        _selectClientAsset(assets, names),
        preview: preview,
        notes: _releaseNotes(value),
      );
    }
  }
  return latest;
}

/// The bundled CLI is delivered through the same platform application package.
/// Native assets provide a public availability hint for standalone installations.
ClientRelease? parseCliReleases(String source, CliBuildInfo build) {
  final suffix = '${build.target}-${build.flavor}';
  final bundle = clientAssetName(build.target);
  final nativeFiles = {
    for (final name in [
      'ekdys-cli',
      'ekdys-worker',
      'ekdys-server',
      'ekdys-key-provider',
    ])
      '$name-$suffix': 64 * 1024 * 1024,
    'release-$suffix.json': 4096,
    'release-$suffix.sig': 128,
  };
  ClientRelease? latest;
  for (final value in _publishedReleases(source)) {
    final version = _stableVersion(value['tag_name'] as String);
    if (version == null ||
        (latest != null && !_newer(version, latest.version))) {
      continue;
    }
    final names = _clientAssetNames(bundle, version);
    final assets = _assets(value['assets'], {
      ...nativeFiles,
      for (final name in names) name: maxClientDownloadBytes,
    });
    final native =
        assets['release-$suffix.sig']?.bytes == 128 &&
        nativeFiles.keys.every(assets.containsKey);
    final archive = _selectClientAsset(assets, names);
    if (native || archive != null) {
      latest = ClientRelease(version, archive, notes: _releaseNotes(value));
    }
  }
  return latest;
}

class ClientUpdates extends ChangeNotifier {
  ClientUpdates({this.fetch});
  final Future<String> Function()? fetch;
  UpdateStatus status = UpdateStatus.idle;
  ClientRelease? release;
  ClientRelease? _currentRelease;
  UpdateStatus cliStatus = UpdateStatus.idle;
  ClientRelease? cliRelease;
  bool cliUpdateAvailable = false;
  bool get busy =>
      status == UpdateStatus.checking || cliStatus == UpdateStatus.checking;
  bool get hasUpdate => release != null || cliUpdateAvailable;
  ReleaseAsset? get updateAsset {
    final client = release;
    final runtime = cliUpdateAvailable ? cliRelease : null;
    if (runtime?.asset != null &&
        (client?.asset == null ||
            _available(runtime!, client!.version, client.preview))) {
      return runtime?.asset;
    }
    return client?.asset;
  }

  ReleaseAsset? get downloadAsset => updateAsset ?? _currentRelease?.asset;

  HttpClient? _client;
  bool _disposed = false;

  Future<String> _download() async {
    final client = HttpClient()
      ..autoUncompress = false
      ..connectionTimeout = const Duration(seconds: 10);
    _client = client;
    final deadline = Timer(
      const Duration(seconds: 10),
      () => client.close(force: true),
    );
    try {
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
      if (response.statusCode == 404) return '[]';
      final encoding = response.headers.value(
        HttpHeaders.contentEncodingHeader,
      );
      if (response.statusCode != 200 ||
          response.contentLength > 262144 ||
          (encoding != null && encoding != 'identity')) {
        throw const FormatException('client_release_response');
      }
      final bytes = BytesBuilder(copy: false);
      await for (final chunk in response) {
        if (bytes.length + chunk.length > 262144) {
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

  Future<void> check(ClientBuildInfo info) => _check(cli: false, (source) {
    final value = parseClientReleases(
      source,
      target: info.target,
      includePreview: info.preview != null,
    );
    final available =
        value != null && _available(value, info.version, info.preview);
    release = available ? value : null;
    _currentRelease =
        value?.version == info.version && value?.preview == info.preview
        ? value
        : null;
    return value == null
        ? UpdateStatus.unavailable
        : available
        ? UpdateStatus.available
        : UpdateStatus.current;
  });

  Future<void> checkCli(CliBuildInfo build, {int? preview}) =>
      _check(cli: true, (source) {
        var value = parseCliReleases(source, build);
        if (preview != null) {
          final bundle = parseClientReleases(
            source,
            target: build.target,
            includePreview: true,
          );
          if (bundle?.asset != null &&
              (value == null ||
                  _available(bundle!, value.version, value.preview))) {
            value = bundle;
          }
        }
        cliRelease = value;
        cliUpdateAvailable =
            value != null && _available(value, build.version, preview);
        return value == null
            ? UpdateStatus.unavailable
            : cliUpdateAvailable
            ? UpdateStatus.available
            : UpdateStatus.current;
      });

  Future<void> _check(
    UpdateStatus Function(String) read, {
    required bool cli,
  }) async {
    if (_disposed || busy) return;
    void update(UpdateStatus next) {
      if (cli) {
        cliStatus = next;
      } else {
        status = next;
      }
      notifyListeners();
    }

    update(UpdateStatus.checking);
    try {
      final source = await (fetch?.call() ?? _download()).timeout(
        const Duration(seconds: 10),
      );
      if (_disposed) return;
      if (source.length > 262144 || utf8.encode(source).length > 262144) {
        throw const FormatException('client_release_size');
      }
      update(read(source));
    } catch (_) {
      if (_disposed) return;
      // A failed check cannot confirm that an earlier available release vanished.
      update(UpdateStatus.failed);
    }
  }

  @override
  void dispose() {
    _disposed = true;
    _client?.close(force: true);
    super.dispose();
  }
}
