import '../sha256.dart';
import 'plugin_metadata.dart';

typedef ServerPluginPackage = ({
  String id,
  String version,
  String publisher,
  String? description,
  String? repository,
  String sha256,
  int packageBytes,
  bool hasLogo,
});

typedef ServerAccountPlugin = ({String sha256, String action});

enum ServerPluginRole { application, extension }

final class ServerPluginSelection {
  const ServerPluginSelection(
    this.application,
    this.extension, {
    this.accountPlugin,
  });

  final ServerPluginPackage? application;
  final ServerPluginPackage? extension;
  final ServerAccountPlugin? accountPlugin;

  ServerPluginPackage? operator [](ServerPluginRole role) => switch (role) {
    ServerPluginRole.application => application,
    ServerPluginRole.extension => extension,
  };

  static final _action = RegExp(r'^[a-z][a-z0-9-]{0,31}$');

  static ServerPluginSelection parse(Object? raw) {
    if (raw
        case {'application': final application, 'extension': final extension}
        when (raw.length == 2 ||
                raw.length == 3 && raw.containsKey('accountPlugin')) &&
            (application != null ||
                extension == null && !raw.containsKey('accountPlugin'))) {
      return ServerPluginSelection(
        _package(application),
        _package(extension),
        accountPlugin: raw.containsKey('accountPlugin')
            ? _accountPlugin(raw['accountPlugin'])
            : null,
      );
    }
    throw const FormatException('account_response_invalid');
  }

  static ServerAccountPlugin _accountPlugin(Object? raw) {
    if (raw case {'sha256': final String sha256, 'action': final String action}
        when raw.length == 2 &&
            isSha256Hex(sha256) &&
            sha256.codeUnits.any((unit) => unit != 48) &&
            _action.firstMatch(action)?.end == action.length) {
      return (sha256: sha256, action: action);
    }
    throw const FormatException('account_response_invalid');
  }

  static ServerPluginPackage? _package(Object? raw) {
    if (raw == null) return null;
    if (raw
        case {
          'id': final String id,
          'version': final String version,
          'publisher': final String publisher,
          'sha256': final String sha256,
          'packageBytes': final int packageBytes,
        }
        when raw.keys.every(
              (key) => const {
                'id',
                'version',
                'publisher',
                'sha256',
                'packageBytes',
                'description',
                'repository',
                'hasLogo',
              }.contains(key),
            ) &&
            (!raw.containsKey('hasLogo') || raw['hasLogo'] == true) &&
            (!raw.containsKey('description') ||
                raw['description'] is String &&
                    (raw['description'] as String).length <= 512) &&
            (!raw.containsKey('repository') ||
                raw['repository'] is String &&
                    (raw['repository'] as String).length <= 1024) &&
            packageBytes > 0 &&
            packageBytes <= maxPluginStorageBytes &&
            isPluginId(id) &&
            isPluginId(publisher) &&
            isPluginVersion(version) &&
            isSha256Hex(sha256)) {
      return (
        id: id,
        version: version,
        publisher: publisher,
        sha256: sha256,
        packageBytes: packageBytes,
        hasLogo: raw['hasLogo'] == true,
        description: raw['description'] as String?,
        repository: raw['repository'] as String?,
      );
    }
    throw const FormatException('account_response_invalid');
  }
}

typedef ServerPluginReview = ({
  String digest,
  int generation,
  bool enabled,
  int lifetimeSeconds,
  List<PluginPermission> permissions,
  Set<String> granted,
});

ServerPluginReview parseServerPluginReview(
  Map value,
  ServerPluginPackage package,
  int generation,
) {
  if (value
      case {
        'state': 'reviewed',
        'review': final String digest,
        'plugin': {
          'id': final String id,
          'sha256': final String sha256,
          'generation': final int revision,
          'enabled': final bool enabled,
          'lifetimeSeconds': final int lifetime,
          'permissions': final Object raw,
          'granted': final List granted,
        },
      }
      when value.length == 3 &&
          (value['plugin'] as Map).length == 7 &&
          lifetime >= 1 &&
          lifetime <= 3600 &&
          id == package.id &&
          sha256 == package.sha256 &&
          revision > 0 &&
          isSha256Hex(digest)) {
    final permissions = parsePluginPermissions(raw);
    final declared = permissions.map((p) => p.capability).toSet();
    if (granted.length <= declared.length &&
        granted.toSet().length == granted.length &&
        granted.every(declared.contains)) {
      return (
        digest: digest,
        generation: generation,
        enabled: enabled,
        lifetimeSeconds: lifetime,
        permissions: permissions,
        granted: Set<String>.unmodifiable(granted.cast<String>()),
      );
    }
  }
  throw const FormatException('account_response_invalid');
}
