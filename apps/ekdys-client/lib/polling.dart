// All supported timer backends can represent a signed 32-bit millisecond delay.
const maxTimerMilliseconds = 0x7fffffff;

/// A missing override follows the app's default, including future changes.
enum PollPeriod {
  workspaceForeground(12),
  workspaceBackground(30, workspaceForeground),
  approvalForeground(30),
  approvalBackground(60, approvalForeground);

  const PollPeriod(this.seconds, [this.foreground]);
  final int seconds;
  final PollPeriod? foreground;

  // Keep a base delay representable by timers with signed millisecond waits.
  static const maxSeconds =
      maxTimerMilliseconds ~/ Duration.millisecondsPerSecond;
  static bool valid(int seconds) => seconds > 0 && seconds <= maxSeconds;

  int minimum(Map<PollPeriod, int> values) {
    final pair = foreground;
    return pair == null ? 1 : values[pair] ?? pair.seconds;
  }

  int automatic(Map<PollPeriod, int> values) {
    final min = minimum(values);
    return seconds < min ? min : seconds;
  }
}

/// Persist just the user's choices, never observed costs or retry deadlines.
final class PollingSettings {
  PollingSettings([Map<PollPeriod, int> values = const {}])
    : overrides = Map.unmodifiable(values) {
    for (final entry in overrides.entries) {
      if (!PollPeriod.valid(entry.value) ||
          entry.value < entry.key.minimum(overrides)) {
        throw const FormatException('invalid_poll_interval');
      }
    }
  }

  factory PollingSettings.read(Object? value) {
    if (value is! Map<String, dynamic>) {
      throw const FormatException('invalid_poll_intervals');
    }
    final overrides = <PollPeriod, int>{};
    for (final period in PollPeriod.values) {
      if (!value.containsKey(period.name)) continue;
      final seconds = value[period.name];
      if (seconds is! int) throw const FormatException('invalid_poll_interval');
      overrides[period] = seconds;
    }
    return PollingSettings(overrides);
  }

  final Map<PollPeriod, int> overrides;
  Map<String, int> toJson() => {
    for (final entry in overrides.entries) entry.key.name: entry.value,
  };

  late final workspaces = _intervals(PollPeriod.workspaceBackground);
  late final approvals = _intervals(PollPeriod.approvalBackground);

  PollIntervals _intervals(PollPeriod background) {
    Duration interval(PollPeriod period) =>
        Duration(seconds: overrides[period] ?? period.seconds);
    return PollIntervals(
      foreground: interval(background.foreground!),
      background: interval(background),
    );
  }
}

/// A hidden window never polls more often than the active window.
final class PollIntervals {
  PollIntervals({required this.foreground, required Duration background})
    : background = background < foreground ? foreground : background {
    if (foreground <= Duration.zero || background <= Duration.zero) {
      throw ArgumentError('Polling intervals must be positive');
    }
  }

  final Duration foreground;
  final Duration background;
}

/// Keep the phase for quick rounds. Leave as much idle time as the last
/// round took, up to one normal interval after a stall.
Duration nextPoll(
  Duration started,
  Duration? finished,
  Duration interval, {
  Duration? planned,
}) {
  final due = planned ?? started + interval;
  if (finished == null) return due;
  final elapsed = finished - started;
  final rested = finished + (elapsed < interval ? elapsed : interval);
  return rested > due ? rested : due;
}

/// Timers truncate fractional milliseconds. Round up so a nearly due check
/// cannot reschedule itself in a zero-delay loop. Long backoffs are armed in
/// segments. Callers with longer deadlines recheck them after every segment.
Duration pollDelay(Duration wait) {
  if (wait <= Duration.zero) return Duration.zero;
  const segment = Duration(milliseconds: maxTimerMilliseconds);
  if (wait >= segment) return segment;
  return Duration(
    milliseconds:
        (wait.inMicroseconds - 1) ~/ Duration.microsecondsPerMillisecond + 1,
  );
}
