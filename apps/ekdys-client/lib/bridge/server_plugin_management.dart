part of 'account_connection.dart';

Map<String, Object?> decodePluginCommand(
  Map<String, Object?> response, {
  bool readOnly = false,
}) {
  final body = response['value'];
  if (body is String &&
      (response['status'] == 'read' ||
          !readOnly && response['status'] == 'committed')) {
    return decodeBoundedObject(body, maxBytes: 3072, maxDepth: 12);
  }
  throw const FormatException('management_plugin_response_invalid');
}

extension ServerPluginManagement on ServerManagement {
  Future<T?> _pluginRequest<T>(
    ServerPluginRole role,
    ServerPluginPackage package,
    int generation,
    String operation,
    Map<String, Object?> fields, {
    required bool mayCommit,
    required T Function(Map<String, Object?> response) accept,
  }) async {
    final status = _status;
    if ((operation != 'plugin-logo' && status['state'] != 'ready') ||
        status['generation'] != generation ||
        ((status['packageSelection'] as Map?)?[role.name]?['sha256'] !=
                package.sha256 &&
            (operation != 'plugin-logo' ||
                (status['packageTarget'] as Map?)?[role.name]?['sha256'] !=
                    package.sha256))) {
      throw PlatformException(code: 'management_plugin_changed');
    }
    final target = {
      'role': role.name,
      'sha256': package.sha256,
      'generation': generation,
    };
    return _request(
      {
        operation: fields.isEmpty ? target : {'target': target, ...fields},
      },
      mayCommit: mayCommit,
      accept: accept,
    );
  }

  Future<Uint8List?> pluginLogo(
    ServerPluginRole role,
    ServerPluginPackage package,
    int generation,
  ) async {
    return _pluginRequest<Uint8List?>(
      role,
      package,
      generation,
      'plugin-logo',
      const {},
      mayCommit: false,
      accept: (result) {
        if (result.length != 3 ||
            result['state'] != 'plugin_logo' ||
            result['sha256'] != package.sha256) {
          throw const FormatException('account_response_invalid');
        }
        return decodePluginLogo(result['png']);
      },
    );
  }

  Future<ServerPluginReview?> reviewPlugin(
    ServerPluginRole role,
    ServerPluginPackage package,
  ) async {
    final generation = _status['generation'] as int;
    return _pluginRequest(
      role,
      package,
      generation,
      'review-plugin',
      const {},
      mayCommit: false,
      accept: (result) => parseServerPluginReview(result, package, generation),
    );
  }

  Future<PluginStorageUsage> pluginStorage(
    ServerPluginRole role,
    ServerPluginPackage package, {
    required int generation,
    PluginStorageKind? clear,
    String? dataRevision,
  }) async {
    final usage = await _pluginRequest(
      role,
      package,
      generation,
      'plugin-storage',
      {
        'operation': switch (clear) {
          null => 'inspect',
          PluginStorageKind.cache => 'clear-cache',
          PluginStorageKind.data => 'delete-data',
        },
        if (clear == PluginStorageKind.data) 'revision': dataRevision,
      },
      mayCommit: clear != null,
      accept: (result) {
        if (result
            case {
              'state': 'storage',
              'dataBytes': final data,
              'dataRevision': final revision,
              'cacheBytes': final int cache,
              'canClearCache': final bool canClearCache,
            }
            when result.length == 5 &&
                cache >= 0 &&
                cache <= maxPluginStorageBytes - package.packageBytes &&
                (data == null ||
                    data is int &&
                        data >= 0 &&
                        data <=
                            maxPluginStorageBytes -
                                package.packageBytes -
                                cache) &&
                (revision == null ||
                    data != null &&
                        revision is String &&
                        _storageRevision.hasMatch(revision) &&
                        int.tryParse(revision) != null) &&
                (clear != PluginStorageKind.data ||
                    data == 0 && revision == null)) {
          return PluginStorageUsage(
            packageBytes: package.packageBytes,
            dataBytes: data as int?,
            cacheBytes: cache,
            canDeleteData: revision != null,
            canClearCache: canClearCache,
            dataRevision: revision as String?,
          );
        }
        throw const FormatException('account_response_invalid');
      },
    );
    if (usage == null) {
      throw PlatformException(code: 'management_plugin_changed');
    }
    return usage;
  }

  static final _storageRevision = RegExp(r'^[1-9][0-9]{0,18}$');

  Future<void> configurePlugin(
    ServerPluginRole role,
    ServerPluginPackage package,
    ServerPluginReview review,
    List<String>? permissions,
  ) async {
    return _pluginRequest(
      role,
      package,
      review.generation,
      'configure-plugin',
      {'review': review.digest, 'permissions': permissions},
      mayCommit: true,
      accept: (result) {
        if (result
            case {
              'state': 'rejected' || 'partial',
              'code': final String code,
              'completed': final int completed,
              'action': String(),
            }
            when result.length == 4 &&
                completed >= 0 &&
                (result['state'] == 'partial') == (completed > 0)) {
          throw PlatformException(code: cliErrorCode(code), details: completed);
        }
        final next = _parseManagementStatus(result);
        if (next['generation'] != review.generation ||
            next['state'] != 'ready') {
          throw const FormatException('account_response_invalid');
        }
        _status = next;
      },
    );
  }

  Future<Map<String, Object?>?> pluginCommand({
    required String plugin,
    required Map<String, String> command,
  }) async {
    final value = jsonEncode(command);
    final readOnly = command['operation'] == 'describe';
    if (utf8.encode(value).length > 176) {
      throw const FormatException('management_plugin_command_invalid');
    }
    return _request(
      {
        'plugin': {'plugin': plugin, 'value': value},
      },
      mayCommit: !readOnly,
      accept: (response) => decodePluginCommand(response, readOnly: readOnly),
    );
  }
}
