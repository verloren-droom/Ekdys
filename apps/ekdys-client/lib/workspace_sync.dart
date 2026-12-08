import 'dart:async';

/// Schedules current workspaces on one cadence for the window.
final class WorkspaceSync {
  Timer? _timer;
  bool _inFlight = false;

  void start({
    required Duration interval,
    Duration? first,
    required Future<void> Function(bool Function() current) sync,
  }) {
    if (_timer != null) return;
    Future<void> tick(Timer timer) async {
      bool current() => identical(_timer, timer);
      if (!current() || _inFlight) return;
      _inFlight = true;
      try {
        await sync(current);
      } finally {
        _inFlight = false;
      }
    }

    void recurring({bool immediate = false}) {
      final timer = _timer = Timer.periodic(interval, tick);
      if (immediate) unawaited(tick(timer));
    }

    if (first == null) {
      recurring();
    } else {
      _timer = Timer(first, () => recurring(immediate: true));
    }
  }

  void stop() {
    _timer?.cancel();
    _timer = null;
  }
}
