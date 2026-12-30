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
                'scope': update.scope,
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

  Future<ServerFilePolicy?> fileTransferPolicy({
    ServerFilePolicy? update,
  }) async {
    if (_status['userDirectory'] != true) return null;
    return _request(
      {
        'file-transfer-policy': update == null
            ? {'operation': 'read'}
            : {
                'operation': 'set',
                'scope': update.scope,
                'revision': update.revision,
                'enabled': update.enabled,
                'maxBytes': update.maxBytes.toString(),
              },
      },
      mayCommit: update != null,
      accept: (response) {
        final scope = response['scope'];
        final bytes = parseFileTransferBytes(response['maxBytes']);
        final enabled = response['enabled'];
        final revision = response['revision'];
        if (response.length != 4 ||
            scope is! String ||
            !isSha256Hex(scope) ||
            enabled is! bool ||
            revision is! int ||
            revision < 0 ||
            revision > maxServerUint32 ||
            bytes == null) {
          throw const FormatException('file_transfer_policy_invalid');
        }
        if (update != null &&
            (scope != update.scope ||
                bytes != update.maxBytes ||
                enabled != update.enabled ||
                revision < update.revision ||
                revision > update.revision + 1)) {
          throw const FormatException('file_transfer_policy_invalid');
        }
        return (
          scope: scope,
          revision: revision,
          enabled: enabled,
          maxBytes: bytes,
        );
      },
    );
  }
}

typedef ServerFilePolicy = ({
  String scope,
  int revision,
  bool enabled,
  BigInt maxBytes,
});

// Rust carries a positive u64 as decimal text on every platform.
final _maxFileBytes = (BigInt.one << 64) - BigInt.one;
final _maxFileDigits = _maxFileBytes.toString().length;

BigInt? parseFileTransferBytes(Object? text, {int shift = 0}) {
  if (text is! String || text.length > _maxFileDigits || shift < 0) return null;
  final value = BigInt.tryParse(text, radix: 10);
  if (value == null ||
      value <= BigInt.zero ||
      value.toString() != text ||
      shift > _maxFileBytes.bitLength - value.bitLength) {
    return null;
  }
  return value << shift;
}
