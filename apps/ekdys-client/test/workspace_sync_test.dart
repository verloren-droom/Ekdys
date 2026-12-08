import 'dart:async';

import 'package:ekdys_client/workspace_sync.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('workspace cadence stays anchored for a simulated day', (
    tester,
  ) async {
    final scheduler = WorkspaceSync();
    addTearDown(scheduler.stop);
    var started = 0;
    var completed = 0;
    scheduler.start(
      interval: const Duration(seconds: 12),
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
    final scheduler = WorkspaceSync();
    addTearDown(scheduler.stop);
    final slow = Completer<void>();
    var oldStarts = 0;
    bool? outgoingCurrent;
    var resumed = 0;
    scheduler.start(
      interval: const Duration(seconds: 12),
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
      interval: const Duration(seconds: 30),
      first: const Duration(seconds: 1),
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
}
