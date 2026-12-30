import 'dart:async';

import '../bridge/account_connection.dart';
import '../diagnostics.dart';
import '../platform/system_notifications.dart';
import '../polling.dart';

/// Each review category keeps its own last attempt, permission and retry state.
final class _Review {
  _Review(this.kind);

  final ClientNotification kind;
  bool muted = false;
  Duration? started;
  Duration? finished;
  int _failures = 0;

  Duration due(Duration interval) {
    final start = started;
    if (start == null) return Duration.zero;
    // Add a base interval per failure, aligned with healthy categories.
    return nextPoll(start, finished, interval * (_failures + 1));
  }

  void success() => _failures = 0;

  void failed(StackTrace stack) {
    // Preserve the last confirmed count and report only the first failure in
    // a streak. Platform exceptions may contain personal data.
    if (++_failures == 1) {
      reportFailure(
        kind == ClientNotification.registration
            ? 'registration_poll_failed'
            : 'avatar_review_poll_failed',
        stack,
      );
    }
  }
}

/// Registration and avatar reviews share the administrator's native channel.
/// Only the visible UI needs counts for categories the OS cannot deliver.
final class ApprovalPoll {
  ApprovalPoll(
    this._account,
    this._notifications,
    this._clock, {
    PollIntervals? intervals,
  }) : _intervals = intervals ?? PollingSettings().approvals {
    _clock.start();
  }

  final AccountConnection _account;
  final SystemNotifications _notifications;
  final Stopwatch _clock;
  PollIntervals _intervals;
  Duration get _interval =>
      _hidden ? _intervals.background : _intervals.foreground;
  var _checks = <ClientNotification, _Review>{};
  Timer? _timer;
  ServerManagement? _owner;
  bool _hidden = false;
  bool _enabled = false;
  bool _reading = false;
  int _revision = 0;

  set intervals(PollIntervals value) {
    if (identical(value, _intervals)) return;
    final previous = _interval;
    _intervals = value;
    if (_interval == previous) return;
    // Retain attempts, permission decisions and server retry deadlines.
    _timer?.cancel();
    _timer = null;
    _schedule();
  }

  void update({required bool enabled, required bool hidden}) {
    final owner = _account.management;
    if (owner == null) {
      if (_owner != null) stop();
      return;
    }
    final changedOwner = owner != _owner;
    if (changedOwner) _checks.clear();
    var changed = changedOwner || hidden != _hidden || enabled != _enabled;
    void include(ClientNotification kind, bool supported) {
      if (!supported) {
        if (_checks.remove(kind) != null) changed = true;
        return;
      }
      final check = _checks.putIfAbsent(kind, () {
        changed = true;
        return _Review(kind);
      });
      if (hidden != _hidden) check.muted = false;
    }

    include(
      ClientNotification.registration,
      owner.status['registrationApprovals'] == true,
    );
    include(
      ClientNotification.avatarReview,
      owner.status['userDirectory'] == true,
    );
    if (changed) {
      _revision++;
      _owner = owner;
      _hidden = hidden;
      _enabled = enabled;
    }
    if (changed || _account.busy) {
      _timer?.cancel();
      _timer = null;
    }
    _schedule();
  }

  void _schedule() {
    final owner = _owner;
    if (!_enabled ||
        owner == null ||
        _reading ||
        _timer != null ||
        _account.busy) {
      return;
    }
    final checks = _checks.values
        .where((check) => !check.muted)
        .toList(growable: false);
    if (checks.isEmpty) return;
    final interval = _interval;
    final next = checks
        .map((check) => check.due(interval))
        .reduce((a, b) => a < b ? a : b);
    final due = next - _clock.elapsed;
    final wait = owner.retryAfter;
    _timer = Timer(
      pollDelay(wait > due ? wait : due),
      () => _read(owner, checks),
    );
  }

  Future<void> _read(ServerManagement owner, List<_Review> checks) async {
    _timer = null;
    final revision = _revision;
    Duration? roundStarted;
    bool current() =>
        _revision == revision &&
        !_account.busy &&
        owner.retryAfter == Duration.zero;
    _reading = true;
    try {
      for (final check in checks) {
        if (!current()) break;
        if (check.due(_interval) > _clock.elapsed) continue;
        while (current()) {
          if (_account.pendingAutomation case final pending?) {
            await pending;
            continue;
          }
          if (!_hidden) break;
          final allowed = await _notifications.canPost(check.kind);
          if (!current()) break;
          if (!allowed) {
            check.muted = true;
            break;
          }
          // Recheck permission if another automatic read took the channel.
          if (_account.pendingAutomation == null) break;
        }
        if (!current()) break;
        // A settings edit can move the due time while the channel or the
        // permission check is pending. Only issued reads own an attempt.
        if (check.muted || check.due(_interval) > _clock.elapsed) continue;
        roundStarted ??= _clock.elapsed;
        try {
          if (check.kind == ClientNotification.registration) {
            await owner.refreshRegistrationCount();
          } else {
            await owner.refreshAvatarSubmissions();
          }
          check.success();
        } catch (error, stack) {
          if (_checks[check.kind] != check) break;
          if (error is AccountFailure && error.retryAfter != null) {
            // A rejected read consumed no slot. Give it first chance when the
            // window reopens, even if only one action fits in each window.
            _checks = {check.kind: check, ..._checks};
            break;
          }
          check.failed(stack);
        }
        check.started = roundStarted;
      }
    } finally {
      // Share the whole round's cost so a slow reply cannot split the next
      // round or trigger a check immediately after draining the channel.
      if (roundStarted != null) {
        final finished = _clock.elapsed;
        for (final check in checks) {
          if (check.started == roundStarted) check.finished = finished;
        }
      }
      _reading = false;
      _schedule();
    }
  }

  void stop() {
    _revision++;
    _enabled = false;
    _timer?.cancel();
    _timer = null;
    _owner = null;
    _checks.clear();
  }
}
