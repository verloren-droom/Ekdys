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

bool validUserDetails(Map<String, Object?> value, String user) {
  if (value.length == 2 && value['id'] == user) {
    return const {'deleted', 'deletion_pending'}.contains(value['status']);
  }
  if (value
      case {
        'id': final String id,
        'enabled': bool(),
        'email': final String email,
        'registeredDevices': final int devices,
        'connections': final addresses,
      }
      when value.length == 5 &&
          id == user &&
          AccountConnection.validAccountMailbox(email) &&
          devices >= 0 &&
          devices <= 8) {
    if (addresses == null) return true;
    if (addresses case {'count': final int count, 'addresses': final List ips}
        when addresses.length == 2 &&
            count >= 0 &&
            ips.length == count.clamp(0, 8)) {
      return ips.every(
        (v) =>
            v is String && !v.contains('/') && canonicalServerNetwork(v) == v,
      );
    }
  }
  return false;
}
