part of 'account_connection.dart';

/// The server returns canonical IPv4 networks. Keep invalid edits in the form.
String? canonicalServerNetwork(String value) {
  final parts = value.split('/');
  if (parts.length > 2) return null;
  final ip = InternetAddress.tryParse(parts.first);
  if (ip == null ||
      ip.type != InternetAddressType.IPv4 ||
      ip.address != parts.first) {
    return null;
  }
  if (parts.length == 1) return ip.address;
  final prefix = int.tryParse(parts.last);
  if (prefix == null || prefix < 0 || prefix > 32 || '$prefix' != parts.last) {
    return null;
  }
  final address = ip.rawAddress.fold(0, (n, b) => (n << 8) | b);
  if (address & ((1 << (32 - prefix)) - 1) != 0) return null;
  return prefix == 32 ? ip.address : value;
}

bool validServerNetworkPolicy(Map<String, Object?> value) {
  if (value
      case {
        'scope': final String scope,
        'revision': final int revision,
        'rules': final Map rules,
      }
      when value.length == 3 &&
          isSha256Hex(scope) &&
          revision >= 0 &&
          revision <= 0xffffffff &&
          rules.length == 4) {
    if (rules case {
      'allow': final List allow,
      'deny': final List deny,
      'maxConnections': final total,
      'maxPerIp': final int perIp,
    }) {
      return (total == null ||
              total is int && total >= 1 && total <= 8 && perIp <= total) &&
          perIp >= 1 &&
          perIp <= 8 &&
          [allow, deny].every(
            (rows) =>
                rows.length <= 32 &&
                rows.toSet().length == rows.length &&
                rows.every(
                  (v) => v is String && canonicalServerNetwork(v) == v,
                ),
          );
    }
  }
  return false;
}

extension ServerPolicies on ServerManagement {
  Future<Map<String, Object?>?> networkPolicy({
    ({String scope, int revision, Map<String, Object?> rules})? update,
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
                'rules': update.rules,
              },
      },
      mayCommit: update != null,
      accept: (response) {
        if (!validServerNetworkPolicy(response)) {
          throw const FormatException('network_policy_invalid');
        }
        if (update != null) {
          final actual = response['rules'] as Map;
          final rules = update.rules;
          if (response['scope'] != update.scope ||
              response['revision'] != update.revision + 1 ||
              actual['maxConnections'] != rules['maxConnections'] ||
              actual['maxPerIp'] != rules['maxPerIp'] ||
              !listEquals(actual['allow'] as List, rules['allow'] as List) ||
              !listEquals(actual['deny'] as List, rules['deny'] as List)) {
            throw const FormatException('network_policy_invalid');
          }
        }
        return response;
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
