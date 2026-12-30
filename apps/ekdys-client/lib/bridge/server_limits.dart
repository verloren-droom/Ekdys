import 'package:flutter/foundation.dart' show mapEquals;

import '../sha256.dart';

/// Unsigned 32-bit values in the server management protocol.
const maxServerUint32 = 0xffffffff;

int? parseServerLimit(String text, {int minimum = 1}) {
  if (text.isEmpty || text.length > maxServerUint32.toString().length) {
    return null;
  }
  final value = int.tryParse(text, radix: 10);
  return value != null &&
          value >= minimum &&
          value <= maxServerUint32 &&
          value.toString() == text
      ? value
      : null;
}

enum RuntimeLimit {
  workers,
  acceptsPerSecond,
  loginsPerSecond,
  messagesPerSecond,
  inboundBytesPerSecond,
  actorQueue,
  outboundQueue(2),
  selectionWorkers;

  const RuntimeLimit([this.minimum = 1]);
  final int minimum;
  static final _byName = values.asNameMap();
}

typedef RuntimeLimits = Map<RuntimeLimit, int>;

/// Only explicit overrides are sent back. Defaults describe the server at read time.
final class ServerRuntimePolicy {
  ServerRuntimePolicy._(
    this.scope,
    this.revision,
    RuntimeLimits limits,
    this.defaults,
  ) : limits = Map.unmodifiable(limits) {
    if (revision < 0 ||
        revision > maxServerUint32 ||
        limits.entries
            .followedBy(defaults.entries)
            .any((e) => e.value < e.key.minimum || e.value > maxServerUint32)) {
      throw const FormatException('runtime_policy_invalid');
    }
  }

  final String scope;
  final int revision;
  final RuntimeLimits limits;
  final RuntimeLimits defaults;

  factory ServerRuntimePolicy.parse(Map<String, Object?> value) {
    const invalid = FormatException('runtime_policy_invalid');
    final scope = value['scope'];
    final revision = value['revision'];
    if (value.length != 4 ||
        scope is! String ||
        !isSha256Hex(scope) ||
        revision is! int) {
      throw invalid;
    }
    RuntimeLimits decode(Object? raw) {
      if (raw is! Map || raw.length > RuntimeLimit.values.length) throw invalid;
      final result = <RuntimeLimit, int>{};
      for (final entry in raw.entries) {
        final field = RuntimeLimit._byName[entry.key];
        final amount = entry.value;
        if (field == null || amount is! int) throw invalid;
        result[field] = amount;
      }
      return result;
    }

    final defaults = decode(value['defaults']);
    if (defaults.length != RuntimeLimit.values.length) throw invalid;
    return ServerRuntimePolicy._(
      scope,
      revision,
      decode(value['limits']),
      Map.unmodifiable(defaults),
    );
  }

  ServerRuntimePolicy withLimits(RuntimeLimits next) =>
      ServerRuntimePolicy._(scope, revision, next, defaults);

  Map<String, int> toWire() => {
    for (final entry in limits.entries) entry.key.name: entry.value,
  };

  bool confirms(ServerRuntimePolicy update) =>
      scope == update.scope &&
      (revision == update.revision || revision == update.revision + 1) &&
      mapEquals(limits, update.limits);
}

/// Rebase independent edits. A cleared field is an edit just like a new value.
({RuntimeLimits merged, Set<RuntimeLimit> conflicts}) reviewRuntimeChanges(
  RuntimeLimits original,
  RuntimeLimits draft,
  RuntimeLimits latest,
) {
  final merged = Map.of(latest);
  final conflicts = <RuntimeLimit>{};
  for (final field in RuntimeLimit.values) {
    final before = original[field],
        mine = draft[field],
        current = latest[field];
    if (mine == before || mine == current) continue;
    if (current != before) {
      conflicts.add(field);
    } else if (mine == null) {
      merged.remove(field);
    } else {
      merged[field] = mine;
    }
  }
  return (merged: merged, conflicts: conflicts);
}
