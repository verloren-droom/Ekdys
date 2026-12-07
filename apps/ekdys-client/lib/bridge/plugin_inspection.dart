import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';

import '../bounded_json.dart';
import '../build_info.dart';
import '../sha256.dart';

typedef PluginInspection = ({
  String id,
  String version,
  String sha256,
  String? archiveSha256,
});

const _timeout = Duration(seconds: 5);
const _maxOutputBytes = 1024;
const _maxExecutableBytes = 32 * 1024 * 1024;
final _pluginId = RegExp(r'^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$');
final _version = RegExp(r'^(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4})){2}$');

Future<PluginInspection> inspectWindowsPlugin(
  String path, {
  required bool archive,
}) async {
  if (!Platform.isWindows || !File(path).isAbsolute) {
    throw const FormatException('plugin_inspection_unavailable');
  }
  final info = await ClientBuildInfo.load();
  final expected = info.cli?.sha256['ekdys-cli'];
  final directory = File(Platform.resolvedExecutable).parent.path;
  final executable = File('$directory\\ekdys-cli.exe');
  if (expected == null || !isSha256Hex(expected)) {
    throw const FormatException('plugin_inspection_unavailable');
  }
  final size = await executable.length();
  if (size < 1 ||
      size > _maxExecutableBytes ||
      (await sha256.bind(executable.openRead(0, size)).single.timeout(_timeout))
              .toString() !=
          expected) {
    throw const FormatException('plugin_inspection_unavailable');
  }

  final child = await Process.start(
    executable.path,
    ['inspect', '--json', if (archive) '--archive', path],
    workingDirectory: directory,
    includeParentEnvironment: false,
  );
  try {
    child.stdin.close().ignore();
    final (exitCode, output, diagnostic) = await (
      child.exitCode,
      _readOutput(child.stdout),
      _readOutput(child.stderr),
    ).wait.timeout(_timeout);
    if (exitCode != 0 || diagnostic.isNotEmpty) {
      throw const FormatException('plugin_inspection_failed');
    }
    final report = decodeBoundedObject(
      utf8.decode(output),
      maxBytes: _maxOutputBytes,
      maxDepth: 1,
    );
    final archiveDigest = report['archiveSha256'];
    if (archive
        ? archiveDigest is! String || !isSha256Hex(archiveDigest)
        : report.containsKey('archiveSha256')) {
      throw const FormatException('plugin_inspection_failed');
    }
    if (report
        case {
          'id': final String id,
          'version': final String version,
          'sha256': final String digest,
        }
        when report.length == (archive ? 4 : 3) &&
            id.length <= 96 &&
            _pluginId.hasMatch(id) &&
            _version.hasMatch(version) &&
            isSha256Hex(digest)) {
      return (
        id: id,
        version: version,
        sha256: digest,
        archiveSha256: archiveDigest as String?,
      );
    }
    throw const FormatException('plugin_inspection_failed');
  } on ParallelWaitError {
    throw const FormatException('plugin_inspection_failed');
  } finally {
    child.kill();
    await child.exitCode.timeout(_timeout);
  }
}

Future<Uint8List> _readOutput(Stream<List<int>> stream) async {
  final bytes = BytesBuilder(copy: false);
  await for (final chunk in stream) {
    if (bytes.length + chunk.length > _maxOutputBytes) {
      throw const FormatException('plugin_inspection_failed');
    }
    bytes.add(chunk);
  }
  return bytes.takeBytes();
}
