import 'package:flutter/foundation.dart' show mapEquals;

const maxServerLimit = 0xffffffff;

int? parseServerLimit(String text, {int minimum = 1}) {
  if (text.isEmpty || text.length > maxServerLimit.toString().length) {
    return null;
  }
  final value = int.tryParse(text, radix: 10);
  return value != null &&
          value >= minimum &&
          value <= maxServerLimit &&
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

/// Only explicit overrides cross the wire. Missing fields use server defaults.
final class ServerRuntimePolicy {
  ServerRuntimePolicy._(this.revision, RuntimeLimits limits)
    : limits = Map.unmodifiable(limits) {
    if (revision < 0 ||
        revision > maxServerLimit ||
        limits.entries.any(
          (e) => e.value < e.key.minimum || e.value > maxServerLimit,
        )) {
      throw const FormatException('runtime_policy_invalid');
    }
  }

  final int revision;
  final RuntimeLimits limits;

  factory ServerRuntimePolicy.parse(Map<String, Object?> value) {
    const invalid = FormatException('runtime_policy_invalid');
    final revision = value['revision'];
    final raw = value['limits'];
    if (value.length != 2 ||
        revision is! int ||
        raw is! Map ||
        raw.length > RuntimeLimit.values.length) {
      throw invalid;
    }
    final limits = <RuntimeLimit, int>{};
    for (final entry in raw.entries) {
      final field = RuntimeLimit._byName[entry.key];
      final amount = entry.value;
      if (field == null || amount is! int) throw invalid;
      limits[field] = amount;
    }
    return ServerRuntimePolicy._(revision, limits);
  }

  ServerRuntimePolicy withLimits(RuntimeLimits next) =>
      ServerRuntimePolicy._(revision, next);

  Map<String, int> toWire() => {
    for (final entry in limits.entries) entry.key.name: entry.value,
  };

  bool confirms(ServerRuntimePolicy update) =>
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
