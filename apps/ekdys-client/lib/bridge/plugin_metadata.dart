import '../bounded_json.dart';
import '../display_text.dart';
import '../l10n/locale.dart';
import '../sha256.dart';

const backgroundRunPermission = 'client.background.run';
const maxPluginStorageBytes = 9007199254740991;

final _pluginName = RegExp(r'^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$');
final _pluginVersion = RegExp(
  r'^(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4})){2}$',
);

bool isPluginName(Object? value) =>
    value is String && value.length <= 96 && _pluginName.hasMatch(value);

bool isPluginVersion(String value) => _pluginVersion.hasMatch(value);

Map<String, T> parsePresentationLanguages<T>(
  Object? value,
  T Function(Object?) parse,
) {
  if (value is! Map<String, dynamic>) {
    throw const FormatException('gui_language_invalid');
  }
  final parsed = <String, T>{};
  for (final entry in value.entries) {
    if (!isLocaleTag(entry.key)) {
      throw const FormatException('gui_language_invalid');
    }
    parsed[entry.key] = parse(entry.value);
  }
  return Map.unmodifiable(parsed);
}

typedef PluginPermission = ({
  String capability,
  String scope,
  String purpose,
  bool required,
});

List<PluginPermission> parsePluginPermissions(Object? values) {
  if (values is! List || values.length > 8) {
    throw const FormatException('plugin_permissions_invalid');
  }
  final permissions = <PluginPermission>[];
  final capabilities = <String>{};
  for (final raw in values) {
    if (raw
        case {
          'capability': final String capability,
          'scope': final String scope,
          'purpose': final String purpose,
          'required': final bool required,
        }
        when raw.length == 4 && capabilities.add(capability)) {
      permissions.add((
        capability: boundedText(capability, 64),
        // api:<provider>/<api>/1/<operation>
        scope: boundedText(scope, 4 + 96 + 1 + 32 + 3 + 32),
        purpose: boundedText(purpose, 256),
        required: required,
      ));
    } else {
      throw const FormatException('plugin_permissions_invalid');
    }
  }
  return List.unmodifiable(permissions);
}

class PluginStorageUsage {
  const PluginStorageUsage({
    required this.packageBytes,
    required this.dataBytes,
    required this.cacheBytes,
    required this.canDeleteData,
    required this.canClearCache,
    this.dataRevision,
  });

  final int packageBytes;
  final int? dataBytes;
  final int? cacheBytes;
  final bool canDeleteData;
  final bool canClearCache;
  final String? dataRevision;

  int? get totalBytes {
    final data = dataBytes;
    final cache = cacheBytes;
    return data == null || cache == null ? null : packageBytes + data + cache;
  }
}

enum PluginStorageKind { data, cache }

String pluginAuthor(Object? value) => displayTitle(boundedText(value, 128));

typedef PluginAbout = ({
  String? author,
  String? description,
  String? repository,
});

typedef PluginUpdate = ({
  String sha256,
  String tag,
  String version,
  String repository,
});

enum PluginUpdateStatus {
  current,
  unavailable,
  unsupportedRepository,
  available,
}

typedef PluginUpdateCheck = ({
  PluginUpdateStatus status,
  PluginUpdate? candidate,
});

PluginUpdateCheck? parseUpdateCheck(
  Map<String, dynamic> values,
  String currentDigest, {
  bool framed = true,
}) {
  PluginUpdateCheck? result;
  final status = values['status'];
  final digest = values['sha256'];
  final header = {if (framed) 'sequence', 'status'};
  final checkStatus = switch (status) {
    'plugin_update_current' => PluginUpdateStatus.current,
    'plugin_update_unavailable' => PluginUpdateStatus.unavailable,
    'plugin_update_unsupported_repository' =>
      PluginUpdateStatus.unsupportedRepository,
    _ => null,
  };
  if (checkStatus != null && exactFields(values, header)) {
    result = (status: checkStatus, candidate: null);
  } else if (status == 'plugin_update_available' &&
      exactFields(values, {
        ...header,
        'sha256',
        'tag',
        'version',
        'repository',
      }) &&
      digest is String) {
    final tag = values['tag'];
    final version = values['version'];
    final repository = values['repository'];
    if (digest != currentDigest &&
        isSha256Hex(digest) &&
        tag is String &&
        tag.length <= 112 &&
        RegExp(r'^plugin-[a-z0-9]+(?:-[a-z0-9]+)*-v[0-9]+\.[0-9]+\.[0-9]+$')
            .hasMatch(tag) &&
        version is String &&
        isPluginVersion(version) &&
        tag.endsWith('-v$version') &&
        repository is String &&
        repository.length <= 1024 &&
        repository.startsWith('https://') &&
        !RegExp(r'[^A-Za-z0-9:/_.#=&-]').hasMatch(repository)) {
      result = (
        status: PluginUpdateStatus.available,
        candidate: (
          sha256: digest,
          tag: tag,
          version: version,
          repository: repository,
        ),
      );
    }
  }
  return result;
}
