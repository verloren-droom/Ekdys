import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/foundation.dart';

import '../build_info.dart';
import 'release_asset.dart';
import 'update_transfer.dart';

export 'release_asset.dart';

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

String? _clientAssetName(
  String? target,
  String version, {
  bool preview = false,
}) => switch (target) {
  'aarch64-apple-darwin' => 'ekdys-$version-macos-arm64.zip',
  'x86_64-apple-darwin' => 'ekdys-$version-macos-x64.zip',
  'aarch64-linux-android' => 'ekdys-$version-android-arm64.apk',
  'x86_64-unknown-linux-gnu' => 'ekdys-$version-linux-x64.tar.gz',
  'x86_64-pc-windows-msvc' when preview => 'ekdys-$version-windows-x64.zip',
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
      final name = _clientAssetName(
        target,
        candidate.displayVersion,
        preview: preview != null,
      );
      final assets = _assets(value['assets'], {?name: maxClientDownloadBytes});
      latest = ClientRelease(
        version,
        assets[name],
        preview: preview,
        notes: _releaseNotes(value),
      );
    }
  }
  return latest;
}

class ClientUpdates extends ChangeNotifier {
  ClientUpdates({this.fetch, ClientUpdateTransfer? transfer})
    : transfer = transfer ?? ClientUpdateTransfer();
  final Future<String> Function()? fetch;
  final ClientUpdateTransfer transfer;
  UpdateStatus status = UpdateStatus.idle;
  ClientRelease? release;
  bool get busy => status == UpdateStatus.checking;
  bool get hasUpdate => release != null;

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

  Future<void> check(ClientBuildInfo info) async {
    if (_disposed || busy || transfer.active) return;
    status = UpdateStatus.checking;
    notifyListeners();
    try {
      final source = await (fetch?.call() ?? _download()).timeout(
        const Duration(seconds: 10),
      );
      if (_disposed) return;
      if (source.length > 262144 || utf8.encode(source).length > 262144) {
        throw const FormatException('client_release_size');
      }
      final value = parseClientReleases(
        source,
        target: info.target,
        includePreview: info.preview != null,
      );
      final available =
          value != null && _available(value, info.version, info.preview);
      release = available ? value : null;
      status = value == null
          ? UpdateStatus.unavailable
          : available
          ? UpdateStatus.available
          : UpdateStatus.current;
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
