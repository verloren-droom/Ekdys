import 'package:flutter/foundation.dart' show listEquals;

import '../sha256.dart';

/// Parse decimal dotted quads consistently without platform DNS or socket APIs.
List<int>? parseServerIPv4(String text) {
  try {
    final octets = Uri.parseIPv4Address(text);
    return octets.join('.') == text ? octets : null;
  } on FormatException {
    return null;
  }
}

/// The server returns canonical IPv4 networks. Keep invalid edits in the form.
String? canonicalServerNetwork(String value) {
  final parts = value.split('/');
  if (parts.length > 2) return null;
  final ip = parseServerIPv4(parts.first);
  if (ip == null) return null;
  if (parts.length == 1) return value;
  final prefix = int.tryParse(parts.last);
  if (prefix == null || prefix < 0 || prefix > 32 || '$prefix' != parts.last) {
    return null;
  }
  final address = ip.fold(0, (n, b) => (n << 8) | b);
  if (address & ((1 << (32 - prefix)) - 1) != 0) return null;
  return prefix == 32 ? parts.first : value;
}

const maxServerConnectionLimit = 0xffffffff;

int? parseServerConnectionLimit(String text) {
  if (text.isEmpty || text.length > 10) return null;
  final value = int.tryParse(text, radix: 10);
  return value != null &&
          value > 0 &&
          value <= maxServerConnectionLimit &&
          value.toString() == text
      ? value
      : null;
}

const maxServerNetworks = 32;
typedef ConnectionLimits = ({int? total, int perIp});

bool validConnectionLimits(ConnectionLimits limits) {
  final (:total, :perIp) = limits;
  return perIp > 0 &&
      perIp <= maxServerConnectionLimit &&
      (total == null || (total >= perIp && total <= maxServerConnectionLimit));
}

List<String>? parseNetworkList(String input) {
  final networks = <String>{};
  for (final line in input.split('\n')) {
    final value = line.trim();
    if (value.isEmpty) continue;
    final network = canonicalServerNetwork(value);
    if (network == null ||
        !networks.add(network) ||
        networks.length > maxServerNetworks) {
      return null;
    }
  }
  return List.unmodifiable(networks);
}

final class NetworkRules {
  NetworkRules({
    required List<String> allow,
    required List<String> deny,
    required this.limits,
  }) : allow = List.unmodifiable(allow),
       deny = List.unmodifiable(deny) {
    if (!validConnectionLimits(limits) ||
        !_valid(this.allow) ||
        !_valid(this.deny)) {
      throw const FormatException('network_policy_invalid');
    }
  }

  final List<String> allow;
  final List<String> deny;
  final ConnectionLimits limits;

  static bool _valid(List<String> entries) =>
      entries.length <= maxServerNetworks &&
      entries.toSet().length == entries.length &&
      entries.every((entry) => canonicalServerNetwork(entry) == entry);

  bool matches(NetworkRules other) =>
      limits == other.limits &&
      listEquals(allow, other.allow) &&
      listEquals(deny, other.deny);

  Map<String, Object?> toWire() => {
    'allow': allow,
    'deny': deny,
    'maxConnections': limits.total,
    'maxPerIp': limits.perIp,
  };
}

final class ServerNetworkPolicy {
  const ServerNetworkPolicy._(this.scope, this.revision, this.rules);
  final String scope;
  final int revision;
  final NetworkRules rules;

  factory ServerNetworkPolicy.parse(Map<String, Object?> value) {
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
      if (rules
          case {
            'allow': final List allow,
            'deny': final List deny,
            'maxConnections': final int? total,
            'maxPerIp': final int perIp,
          }
          when allow.length <= maxServerNetworks &&
              deny.length <= maxServerNetworks &&
              allow.every((v) => v is String) &&
              deny.every((v) => v is String)) {
        return ServerNetworkPolicy._(
          scope,
          revision,
          NetworkRules(
            allow: allow.cast<String>(),
            deny: deny.cast<String>(),
            limits: (total: total, perIp: perIp),
          ),
        );
      }
    }
    throw const FormatException('network_policy_invalid');
  }

  ServerNetworkPolicy withRules(NetworkRules next) =>
      ServerNetworkPolicy._(scope, revision, next);

  bool confirms(ServerNetworkPolicy update) =>
      scope == update.scope &&
      (revision == update.revision || revision == update.revision + 1) &&
      rules.matches(update.rules);
}

enum NetworkField { allow, deny, limits }

/// Read-only reconciliation. Never carry a draft across deployments, replay a
/// write, or combine connection limits that were validated as different pairs.
typedef NetworkReview = ({
  NetworkRules current,
  NetworkRules edited,
  Set<NetworkField> conflicts,
});

NetworkReview reviewNetworkChanges(
  NetworkRules original,
  NetworkRules draft,
  NetworkRules latest,
) {
  final conflicts = <NetworkField>{};
  (T, T) merge<T>(
    NetworkField field,
    T before,
    T mine,
    T theirs,
    bool Function(T, T) same,
  ) {
    if (same(mine, before) || same(mine, theirs)) return (theirs, theirs);
    if (same(theirs, before)) return (mine, mine);
    conflicts.add(field);
    return (theirs, mine);
  }

  final allow = merge(
    NetworkField.allow,
    original.allow,
    draft.allow,
    latest.allow,
    listEquals,
  );
  final deny = merge(
    NetworkField.deny,
    original.deny,
    draft.deny,
    latest.deny,
    listEquals,
  );
  final limits = merge(
    NetworkField.limits,
    original.limits,
    draft.limits,
    latest.limits,
    (a, b) => a == b,
  );
  return (
    current: NetworkRules(allow: allow.$1, deny: deny.$1, limits: limits.$1),
    edited: NetworkRules(allow: allow.$2, deny: deny.$2, limits: limits.$2),
    conflicts: Set.unmodifiable(conflicts),
  );
}
