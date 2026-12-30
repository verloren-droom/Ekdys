part of 'account_connection.dart';

String? encodePluginCommand(Map<String, String> command) {
  const maxBytes = 176;
  if (command.values.any((value) => value.length > maxBytes)) return null;
  final encoded = jsonEncode(command);
  return utf8.encode(encoded).length <= maxBytes ? encoded : null;
}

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
  bool _hasPackage(
    ServerPluginRole role,
    String digest, {
    required bool includeTarget,
  }) =>
      (_status['packageSelection'] as Map?)?[role.name]?['sha256'] == digest ||
      includeTarget &&
          (_status['packageTarget'] as Map?)?[role.name]?['sha256'] == digest;

  Future<T?> _pluginRequest<T>(
    ServerPluginRole role,
    ServerPluginPackage package,
    int generation,
    String operation,
    Map<String, Object?> fields, {
    required bool mayCommit,
    required T Function(Map<String, Object?> response) accept,
  }) async {
    final logo = operation == 'plugin-logo';
    if ((!logo && _status['state'] != 'ready') ||
        _status['generation'] != generation ||
        !_hasPackage(role, package.sha256, includeTarget: logo)) {
      throw const AccountFailure(code: 'management_plugin_changed');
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
      background: logo,
      accept: accept,
    );
  }

  ValueListenable<Uint8List?>? pluginLogo(
    ServerPluginRole role,
    ServerPluginPackage package,
  ) {
    final generation = _status['generation'] as int;
    if (!package.hasLogo ||
        generation <= 0 ||
        _connection.management != this ||
        !_hasPackage(role, package.sha256, includeTarget: true)) {
      return null;
    }
    return _logos.source((role, package.sha256), (wanted) async {
      while (wanted() && _connection.management == this) {
        if (_connection.busy) {
          await (_connection._channelChange ??= Completer<void>()).future;
        } else if (_connection._backgroundOperation case final pending?) {
          await pending.future;
        } else {
          return _readLogo(role, package, generation);
        }
      }
      return null;
    });
  }

  Future<Uint8List?> _readLogo(
    ServerPluginRole role,
    ServerPluginPackage package,
    int generation,
  ) => _pluginRequest<Uint8List?>(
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
      throw const AccountFailure(code: 'management_plugin_changed');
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
          throw AccountFailure(code: cliErrorCode(code), completed: completed);
        }
        final next = _parseManagementStatus(result);
        if (next['generation'] != review.generation ||
            next['state'] != 'ready') {
          throw const FormatException('account_response_invalid');
        }
        _replaceStatus(next);
      },
    );
  }

  Future<Map<String, Object?>?> pluginCommand({
    required String plugin,
    required Map<String, String> command,
  }) async {
    final value = encodePluginCommand(command);
    final readOnly = command['operation'] == 'describe';
    if (value == null) {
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
