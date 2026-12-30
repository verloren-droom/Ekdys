import 'dart:async';

import 'polling.dart';

typedef WorkspaceSyncCallback = Future<void> Function(bool Function() current);

/// A single monotonic schedule for all workspaces, including detached views.
final class WorkspaceSync {
  WorkspaceSync(
    this._clock, {
    PollIntervals? intervals,
    this.resumeDelay = const Duration(seconds: 1),
  }) : _intervals = intervals ?? PollingSettings().workspaces {
    if (resumeDelay <= Duration.zero) {
      throw ArgumentError('Workspace resume delay must be positive');
    }
    _clock.start();
  }

  final Stopwatch _clock;
  PollIntervals _intervals;
  final Duration resumeDelay;
  Timer? _timer;
  Completer<void>? _rest;
  late Duration _restAt;
  bool? _background;
  Duration get _interval =>
      _background == true ? _intervals.background : _intervals.foreground;
  Duration? _lastCheck;
  Duration? _lastCompletion;
  late Duration _due;
  late WorkspaceSyncCallback _sync;
  bool _inFlight = false;
  int _revision = 0;

  set intervals(PollIntervals value) {
    if (identical(value, _intervals)) return;
    final previous = _interval;
    _intervals = value;
    if (_background == null || _interval == previous) return;
    // Preserve any running batch and its rest timer. A shorter interval may
    // make one check due now, never a burst of missed checks.
    _due = _lastCheck! + _interval;
    if (_inFlight) {
      _restAt = _restAt - previous ~/ 2 + _interval ~/ 2;
      return;
    }
    _timer?.cancel();
    _schedule(rescheduled: true);
  }

  void start({
    required bool background,
    bool resuming = false,
    required WorkspaceSyncCallback sync,
  }) {
    _sync = sync;
    if (_background == background) return;
    _cancelWait();
    _revision++;
    _background = background;
    final now = _clock.elapsed;
    // Regaining focus must not turn a recent check into a burst of requests.
    final earliest = (_lastCheck ??= now) + _interval;
    _due = now + (resuming ? resumeDelay : _interval);
    if (_due < earliest) _due = earliest;
    if (!_inFlight) _schedule();
  }

  void _schedule({bool rescheduled = false}) {
    if (_background == null) return;
    final interval = _interval;
    final now = _clock.elapsed;
    // Preserve the original phase after slow replies, without waking to
    // discard ticks or replaying work missed during suspension.
    if (rescheduled && _due <= now) {
      _due = now;
    } else if (_due <= now) {
      final missed = (now - _due).inMicroseconds ~/ interval.inMicroseconds;
      _due += interval * (missed + 1);
    }
    _due = nextPoll(_lastCheck!, _lastCompletion, interval, planned: _due);
    _timer = Timer(pollDelay(_due - now), _tick);
  }

  Future<void> _tick() async {
    final now = _clock.elapsed;
    if (now < _due) {
      _timer = Timer(pollDelay(_due - now), _tick);
      return;
    }
    final revision = _revision;
    _lastCheck = now;
    _restAt = _lastCheck! + _interval ~/ 2;
    _lastCompletion = null;
    _due += _interval;
    _inFlight = true;
    try {
      await _sync(() => _revision == revision);
    } finally {
      _inFlight = false;
      if (_revision == revision) _lastCompletion = _clock.elapsed;
      _schedule();
    }
  }

  /// A large queue yields the account channel between owners, without
  /// postponing the remaining plugins until the next full interval.
  Future<void>? restIfDue() {
    if (_clock.elapsed < _restAt) return null;
    final rest = _rest = Completer<void>();
    _timer = Timer(pollDelay(resumeDelay), () {
      _restAt = _clock.elapsed + _interval ~/ 2;
      _rest = null;
      rest.complete();
    });
    return rest.future;
  }

  void _cancelWait() {
    _timer?.cancel();
    _timer = null;
    _rest?.complete();
    _rest = null;
  }

  void stop({bool retainCadence = false}) {
    _cancelWait();
    _background = null;
    _revision++;
    if (!retainCadence) {
      _lastCheck = null;
      _lastCompletion = null;
    }
  }
}
