import 'dart:async';

import 'package:ekdys_client/polling.dart';
import 'package:ekdys_client/workspace_sync.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('polling validates intervals and never truncates a positive wait', () {
    const second = Duration(seconds: 1);
    expect(
      () => PollIntervals(foreground: Duration.zero, background: second),
      throwsArgumentError,
    );
    expect(
      () => PollIntervals(foreground: second, background: Duration.zero),
      throwsArgumentError,
    );
    final intervals = PollIntervals(foreground: second * 2, background: second);
    expect(intervals.background, intervals.foreground);
    expect(pollDelay(-second), Duration.zero);
    expect(pollDelay(second), second);
    expect(pollDelay(const Duration(microseconds: 1001)).inMilliseconds, 2);
    expect(pollDelay(const Duration(microseconds: 1)).inMilliseconds, 1);
  });

  testWidgets('long waits use timer segments without issuing early checks', (
    tester,
  ) async {
    const segment = Duration(milliseconds: maxTimerMilliseconds);
    const remainder = Duration(milliseconds: 1);
    final interval = segment + remainder;
    expect(pollDelay(interval), segment);
    final scheduler = WorkspaceSync(
      tester.binding.clock.stopwatch(),
      intervals: PollIntervals(foreground: interval, background: interval),
    );
    addTearDown(scheduler.stop);
    var checks = 0;
    scheduler.start(
      background: false,
      sync: (current) async {
        checks++;
      },
    );
    await tester.pump(segment);
    expect(checks, 0);
    await tester.pump(remainder);
    expect(checks, 1);
  });

  testWidgets(
    'editing an interval during a batch preserves the round and its rest',
    (tester) async {
      final clock = tester.binding.clock.stopwatch();
      final scheduler = WorkspaceSync(clock);
      addTearDown(scheduler.stop);
      final starts = <int>[];
      bool? accepted;
      scheduler.start(
        background: false,
        sync: (current) async {
          starts.add(clock.elapsed.inSeconds);
          if (starts.length == 1) {
            await Future<void>.delayed(const Duration(seconds: 7));
            await scheduler.restIfDue();
            accepted = current();
          }
        },
      );
      await tester.pump(const Duration(seconds: 19));
      scheduler.intervals = PollingSettings({PollPeriod.workspaceForeground: 2})
          .workspaces;
      await tester.pump(const Duration(seconds: 5));
      scheduler.stop();
      expect(accepted, isTrue);
      expect(starts, [12, 22, 24]);
    },
  );

  testWidgets('workspace cadence stays anchored for a simulated day', (
    tester,
  ) async {
    final scheduler = WorkspaceSync(tester.binding.clock.stopwatch());
    addTearDown(scheduler.stop);
    var started = 0;
    var completed = 0;
    scheduler.start(
      background: false,
      sync: (current) async {
        started++;
        await Future<void>.delayed(const Duration(seconds: 4));
        if (current()) completed++;
      },
    );
    await tester.pump(const Duration(days: 1));
    expect(started, 7200);
    expect(completed, 7199);
    scheduler.stop();
    await tester.pump(const Duration(seconds: 4));
    expect(completed, 7199);
  });

  testWidgets('missed ticks and a resume do not overlap the outgoing sync', (
    tester,
  ) async {
    final scheduler = WorkspaceSync(tester.binding.clock.stopwatch());
    addTearDown(scheduler.stop);
    final slow = Completer<void>();
    var oldStarts = 0;
    bool? outgoingCurrent;
    var resumed = 0;
    scheduler.start(
      background: false,
      sync: (current) async {
        oldStarts++;
        await slow.future;
        outgoingCurrent = current();
      },
    );
    await tester.pump(const Duration(minutes: 10));
    expect(oldStarts, 1);
    scheduler.stop();
    scheduler.start(
      background: true,
      resuming: true,
      sync: (_) async {
        resumed++;
      },
    );
    await tester.pump(const Duration(seconds: 65));
    expect(resumed, 0);
    slow.complete();
    await tester.pump();
    expect(outgoingCurrent, isFalse);
    expect(resumed, 0);
    await tester.pump(const Duration(seconds: 26));
    expect(resumed, 1);
    scheduler.stop();
  });

  testWidgets('the whole queue determines rest and fast rounds reset it', (
    tester,
  ) async {
    final clock = tester.binding.clock.stopwatch();
    final scheduler = WorkspaceSync(clock);
    addTearDown(scheduler.stop);
    final starts = <int>[];
    scheduler.start(
      background: false,
      sync: (_) async {
        starts.add(clock.elapsed.inSeconds);
        if (starts.length == 1) {
          for (var i = 0; i < 3; i++) {
            await Future<void>.delayed(const Duration(seconds: 3));
          }
        }
      },
    );
    // Three short requests occupy nine seconds. A fresh round at second 24
    // would leave the shared account channel idle for just three seconds.
    await tester.pump(const Duration(seconds: 42));
    scheduler.stop();
    expect(starts, [12, 30, 42]);
  });

  testWidgets('a stalled tray round rests once without catch-up reads', (
    tester,
  ) async {
    final clock = tester.binding.clock.stopwatch();
    final scheduler = WorkspaceSync(clock);
    addTearDown(scheduler.stop);
    final starts = <int>[];
    scheduler.start(
      background: true,
      sync: (_) async {
        starts.add(clock.elapsed.inSeconds);
        if (starts.length == 1) {
          await Future<void>.delayed(const Duration(seconds: 89));
        }
      },
    );
    await tester.pump(const Duration(seconds: 179));
    scheduler.stop();
    expect(starts, [30, 149, 179]);
  });

  testWidgets('equal configured intervals still retire the outgoing mode', (
    tester,
  ) async {
    final clock = tester.binding.clock.stopwatch();
    final scheduler = WorkspaceSync(
      clock,
      intervals: PollIntervals(
        foreground: const Duration(seconds: 5),
        background: const Duration(seconds: 5),
      ),
      resumeDelay: const Duration(seconds: 2),
    );
    addTearDown(scheduler.stop);
    final slow = Completer<void>();
    bool? accepted;
    scheduler.start(
      background: true,
      sync: (current) async {
        await slow.future;
        accepted = current();
      },
    );
    await tester.pump(const Duration(seconds: 15));
    final starts = <int>[];
    scheduler.start(
      background: false,
      resuming: true,
      sync: (_) async => starts.add(clock.elapsed.inSeconds),
    );
    slow.complete();
    await tester.pump(const Duration(seconds: 7));
    scheduler.stop();
    expect(accepted, isFalse);
    expect(starts, [17, 22]);
  });
}
