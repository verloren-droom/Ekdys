import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/foundation.dart';

import '../build_info.dart';

const clientRepository = 'verloren-droom/Ekdys';

enum UpdateStatus { idle, checking, unavailable, current, available, failed }

class ClientRelease {
  const ClientRelease(this.version, this.asset);
  final String version;
  final ReleaseAsset? asset;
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

List<int> _version(String text) {
  if (!RegExp(r'^\d{1,5}\.\d{1,5}\.\d{1,5}$').hasMatch(text)) {
    throw const FormatException('client_release_version');
  }
  return text.split('.').map(int.parse).toList();
}

bool _newer(String candidate, String current) {
  final a = _version(candidate);
  final b = _version(current);
  for (var i = 0; i < a.length; i++) {
    if (a[i] != b[i]) return a[i] > b[i];
  }
  return false;
}

Iterable<Map<String, dynamic>> _publishedReleases(String source) sync* {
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
    if (value['draft'] == false && value['prerelease'] == false) yield value;
  }
}

/// Public availability hints only; never authenticates or installs executables.
ClientRelease? parseClientReleases(String source, {String? target}) {
  ClientRelease? latest;
  final name = clientAssetName(target);
  for (final value in _publishedReleases(source)) {
    final tag = value['tag_name'] as String;
    if (!RegExp(r'^client-v\d{1,5}\.\d{1,5}\.\d{1,5}$').hasMatch(tag)) continue;
    final version = tag.substring('client-v'.length);
    if (latest == null || _newer(version, latest.version)) {
      final assets = _assets(value['assets'], {?name: maxClientDownloadBytes});
      latest = ClientRelease(version, assets[name]);
    }
  }
  return latest;
}

typedef CliReleaseCheck = ({BigInt latest, BigInt? installed});

/// Compare the two runtime assets by their bytes before desktop code signing.
CliReleaseCheck? parseCliReleases(String source, CliBuildInfo build) {
  const programs = ['ekdys-cli', 'ekdys-worker'];
  final suffix = '${build.target}-${build.flavor}';
  final tag = RegExp('^build-([1-9][0-9]{0,19})-${RegExp.escape(suffix)}\$');
  final fileLimits = {
    for (final name in [...programs, 'ekdys-server', 'ekdys-key-provider'])
      '$name-$suffix': 64 * 1024 * 1024,
    'release-$suffix.json': 4096,
    'release-$suffix.sig': 128,
  };
  final maxSequence = BigInt.one << 64;
  BigInt? latest;
  BigInt? installed;
  final seen = <BigInt>{};
  for (final value in _publishedReleases(source)) {
    final match = tag.firstMatch(value['tag_name'] as String);
    if (match == null) continue;
    final sequence = BigInt.parse(match.group(1)!);
    if (sequence >= maxSequence || !seen.add(sequence)) {
      throw const FormatException('cli_release_sequence');
    }
    final assets = _assets(value['assets'], fileLimits);
    if (assets.length != fileLimits.length ||
        assets['release-$suffix.sig']!.bytes != 128) {
      continue;
    }
    if (latest == null || sequence > latest) latest = sequence;
    if (programs.every(
          (name) => assets['$name-$suffix']!.sha256 == build.sha256[name],
        ) &&
        (installed == null || sequence > installed)) {
      installed = sequence;
    }
  }
  return latest == null ? null : (latest: latest, installed: installed);
}

class ClientUpdates extends ChangeNotifier {
  ClientUpdates({this.fetch});
  final Future<String> Function()? fetch;
  UpdateStatus status = UpdateStatus.idle;
  ClientRelease? release;
  UpdateStatus cliStatus = UpdateStatus.idle;
  CliReleaseCheck? cliRelease;
  bool get busy =>
      status == UpdateStatus.checking || cliStatus == UpdateStatus.checking;
  bool get hasUpdate =>
      release != null ||
      switch (cliRelease) {
        (latest: final latest, installed: final BigInt installed) =>
          latest > installed,
        _ => false,
      };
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
    final value = parseClientReleases(source, target: info.target);
    final available = value != null && _newer(value.version, info.version);
    release = available ? value : null;
    return value == null
        ? UpdateStatus.unavailable
        : available
        ? UpdateStatus.available
        : UpdateStatus.current;
  });

  Future<void> checkCli(CliBuildInfo build) => _check(cli: true, (source) {
    final value = parseCliReleases(source, build);
    cliRelease = value;
    return value == null
        ? UpdateStatus.unavailable
        : value.latest == value.installed
        ? UpdateStatus.current
        : UpdateStatus.available;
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
