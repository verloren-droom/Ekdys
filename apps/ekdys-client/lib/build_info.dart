import 'dart:convert';

class ClientBuildInfo {
  const ClientBuildInfo({
    required this.version,
    this.target,
    this.cli,
    this.preview,
  });
  final String version;
  final String? target;
  final CliBuildInfo? cli;
  final int? preview;

  factory ClientBuildInfo.parse(String source, String? installedTarget) {
    final value = jsonDecode(source) as Map<String, dynamic>;
    final client = value['client'] as Map<String, dynamic>;
    final cli = value['cli'] as Map<String, dynamic>?;
    final target = client['target'] == installedTarget ? installedTarget : null;
    return ClientBuildInfo(
      version: client['version'] as String,
      preview: client['preview'] as int?,
      target: target,
      cli: cli == null || target == null || cli['target'] != target
          ? null
          : CliBuildInfo(
              version: cli['version'] as String,
              target: cli['target'] as String,
              flavor: cli['flavor'] as String,
              sha256: Map.unmodifiable(
                (cli['sha256'] as Map).cast<String, String>(),
              ),
            ),
    );
  }
}

final class CliBuildInfo {
  const CliBuildInfo({
    required this.version,
    required this.target,
    required this.flavor,
    required this.sha256,
  });

  final String version;
  final String target;
  final String flavor;
  final Map<String, String> sha256;
}
