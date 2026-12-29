part of 'account_connection.dart';

extension ServerPolicies on ServerManagement {
  Future<ServerRuntimePolicy?> runtimePolicy({
    ServerRuntimePolicy? update,
  }) async {
    if (_status['userDirectory'] != true) return null;
    return _request(
      {
        'runtime-policy': update == null
            ? {'operation': 'read'}
            : {
                'operation': 'set',
                'revision': update.revision,
                'limits': update.toWire(),
              },
      },
      mayCommit: update != null,
      accept: (response) {
        final receipt = ServerRuntimePolicy.parse(response);
        if (update != null && !receipt.confirms(update)) {
          throw const FormatException('runtime_policy_invalid');
        }
        return receipt;
      },
    );
  }

  Future<ServerNetworkPolicy?> networkPolicy({
    ServerNetworkPolicy? update,
  }) async {
    if (_status['userDirectory'] != true) return null;
    return _request(
      {
        'network-policy': update == null
            ? {'operation': 'read'}
            : {
                'operation': 'set',
                'scope': update.scope,
                'revision': update.revision,
                'rules': update.rules.toWire(),
              },
      },
      mayCommit: update != null,
      accept: (response) {
        final receipt = ServerNetworkPolicy.parse(response);
        if (update != null && !receipt.confirms(update)) {
          throw const FormatException('network_policy_invalid');
        }
        return receipt;
      },
    );
  }

  Future<Map<String, Object?>?> fileTransferPolicy({
    ({int revision, bool enabled, String maxBytes})? update,
  }) async {
    if (_status['userDirectory'] != true) return null;
    return _request(
      {
        'file-transfer-policy': update == null
            ? {'operation': 'read'}
            : {
                'operation': 'set',
                'revision': update.revision,
                'enabled': update.enabled,
                'maxBytes': update.maxBytes,
              },
      },
      mayCommit: update != null,
      accept: (response) {
        final bytes = response['maxBytes'];
        final revision = response['revision'];
        if (response.length != 3 ||
            response['enabled'] is! bool ||
            revision is! int ||
            revision < 0 ||
            revision > 0xffffffff ||
            bytes is! String ||
            !RegExp(r'^[1-9][0-9]{0,19}$').hasMatch(bytes) ||
            BigInt.parse(bytes).bitLength > 64) {
          throw const FormatException('file_transfer_policy_invalid');
        }
        if (update != null &&
            (bytes != update.maxBytes ||
                response['enabled'] != update.enabled ||
                revision < update.revision ||
                revision > update.revision + 1)) {
          throw const FormatException('file_transfer_policy_invalid');
        }
        return response;
      },
    );
  }
}
