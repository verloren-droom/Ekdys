import 'dart:convert';

import '../bounded_json.dart';
import '../display_text.dart';
import '../plugin_package.dart';
import '../sha256.dart';
import '../platform/bundled_cli_command.dart';
import '../platform/cli_launcher.dart';
import 'plugin_metadata.dart';

typedef PluginInspection = ({
  String name,
  String version,
  String sha256,
  String? archiveSha256,
  int packageBytes,
  String? navigationLabel,
  Map<String, String> navigationLabels,
});
typedef LocalPluginInspector = Future<PluginInspection> Function(
  String path, {
  required bool archive,
  String? expectedPackageSha256,
  String? expectedArchiveSha256,
});
typedef LocalPluginUpdateChecker = Future<PluginUpdateCheck> Function(
  String path,
  String expectedSha256,
  CliCommandCancellation cancellation,
);

const _timeout = Duration(seconds: 5);
const _maxOutputBytes = 2048;

Future<PluginInspection> inspectBundledPlugin(
  BundledCliCommand cli,
  String path, {
  required bool archive,
  String? expectedPackageSha256,
  String? expectedArchiveSha256,
}) async {
  if (!isAbsolutePath(path)) {
    throw const FormatException('plugin_inspection_unavailable');
  }
  final (exitCode, output, diagnostic) = await cli.run(
    [
      'inspect',
      '--json',
      if (archive) '--archive',
      if (expectedPackageSha256 != null) ...['--sha256', expectedPackageSha256],
      if (expectedArchiveSha256 != null) ...[
        '--archive-sha256',
        expectedArchiveSha256,
      ],
      path,
    ],
    timeout: _timeout,
    maxOutputBytes: _maxOutputBytes,
    unavailable: 'plugin_inspection_unavailable',
    failed: 'plugin_inspection_failed',
  );
  if (exitCode != 0 && output.isEmpty) {
    final code = switch (utf8.decode(diagnostic, allowMalformed: true)) {
      'package_reference_mismatch\n' => 'package_reference_mismatch',
      'package_archive_reference_mismatch\n' =>
        'package_archive_reference_mismatch',
      _ => 'plugin_inspection_failed',
    };
    throw FormatException(code);
  }
  if (exitCode != 0 || diagnostic.isNotEmpty) {
    throw const FormatException('plugin_inspection_failed');
  }
  final report = decodeBoundedObject(
    utf8.decode(output),
    maxBytes: _maxOutputBytes,
    maxDepth: 2,
  );
  return parsePluginInspection(report, archive: archive);
}

PluginInspection parsePluginInspection(Object? value, {required bool archive}) {
  if (value is! Map<String, dynamic>) {
    throw const FormatException('plugin_inspection_failed');
  }
  final report = value;
  final archiveDigest = report['archiveSha256'];
  if (archive
      ? archiveDigest is! String || !isSha256Hex(archiveDigest)
      : report.containsKey('archiveSha256')) {
    throw const FormatException('plugin_inspection_failed');
  }
  if (report
      case {
        'name': final String name,
        'version': final String version,
        'sha256': final String digest,
        'packageBytes': final int bytes,
        'navigationLabel': final label,
        'navigationLabels': final labels,
      }
      when report.length == (archive ? 7 : 6) &&
          bytes > 0 &&
          bytes <=
              maxPluginManifestBytes +
                  maxPluginSourceBytes +
                  maxPluginResourcesBytes &&
          (labels == null || label is String) &&
          isPluginName(name) &&
          isPluginVersion(version) &&
          isSha256Hex(digest)) {
    return (
      name: name,
      version: version,
      sha256: digest,
      archiveSha256: archiveDigest as String?,
      packageBytes: bytes,
      navigationLabel: label == null
          ? null
          : displayTitle(boundedText(label, 128)),
      navigationLabels: labels == null
          ? const <String, String>{}
          : parsePresentationLanguages(
              labels,
              (text) => displayTitle(boundedText(text, 128)),
            ),
    );
  }
  throw const FormatException('plugin_inspection_failed');
}

Future<PluginUpdateCheck> checkBundledPluginUpdate(
  BundledCliCommand cli,
  String path,
  String expectedSha256,
  CliCommandCancellation cancellation,
) async {
  const failure = 'plugin_update_response_invalid';
  const maxOutputBytes = 2048;
  if (!isAbsolutePath(path) || !isSha256Hex(expectedSha256)) {
    throw const FormatException(failure);
  }
  final (exitCode, output, diagnostic) = await cli.run(
    ['package', 'check-update', path, '--sha256', expectedSha256],
    timeout: const Duration(seconds: 16),
    maxOutputBytes: maxOutputBytes,
    unavailable: failure,
    failed: failure,
    cancellation: cancellation,
  );
  if (exitCode != 0 && output.isEmpty) {
    throw FormatException(switch (utf8.decode(diagnostic).trimRight()) {
      'package_reference_mismatch' => 'package_reference_mismatch',
      'package_operation_unavailable' => 'package_operation_unavailable',
      _ => failure,
    });
  }
  if (exitCode != 0 || diagnostic.isNotEmpty) {
    throw const FormatException(failure);
  }
  final report = decodeBoundedObject(
    utf8.decode(output),
    maxBytes: maxOutputBytes,
    maxDepth: 1,
  );
  return parseUpdateCheck(report, expectedSha256, framed: false) ??
      (throw const FormatException(failure));
}
