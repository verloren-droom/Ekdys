import 'dart:async';

import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/polling.dart';
import 'package:ekdys_client/workspace_owners.dart';
import 'package:ekdys_client/workspace_sync.dart';
import 'package:flutter_test/flutter_test.dart';

class _Runtime extends CliConnection {
  void disconnect() => notifyListeners();
}

class _Owner extends ClientBridge {
  _Owner(int id) : tray = id.isEven {
    plugin = 'example.p$id';
  }
  bool tray;
  int visits = 0, checks = 0, generation = 1;
  int completed = 0;
  Completer<void>? waiting;
  @override
  bool get canSync => true;
  @override
  bool get canSyncInTray {
    checks++;
    return tray;
  }

  @override
  int get widgetGeneration => generation;
  @override
  Future<void> syncWorkspace({
    required bool background,
    required bool Function() currentRound,
  }) async {
    visits++;
    await waiting?.future;
    if (currentRound()) completed++;
  }

  void allowTray(bool allowed) {
    tray = allowed;
    notifyListeners();
  }

  void replace(String next) {
    plugin = next;
    generation++;
    notifyListeners();
  }
}

void main() {
  Future<void> interruptAfter(
    WorkspaceOwners owners,
    _Owner expected, {
    required bool background,
    void Function()? whileWaiting,
  }) async {
    var current = true;
    final visits = expected.visits;
    final gate = expected.waiting = Completer<void>();
    final round = owners.sync(
      background: background,
      currentRound: () => current,
    );
    expect(expected.visits, visits + 1);
    whileWaiting?.call();
    current = false;
    gate.complete();
    await round;
    expected.waiting = null;
  }

  test('interrupted foreground and tray rounds each resume in turn', () async {
    final owners = WorkspaceOwners((_) {});
    addTearDown(owners.dispose);
    final plugins = List.generate(4, _Owner.new);
    plugins.forEach(owners.add);
    final tray = plugins.where((owner) => owner.tray).toList();
    for (final (index, owner) in plugins.indexed) {
      owners.setHidden(false);
      await interruptAfter(owners, owner, background: false);
      owners.setHidden(true);
      await interruptAfter(owners, tray[index % tray.length], background: true);
    }
    expect(plugins.map((owner) => owner.visits), [3, 1, 3, 1]);
    expect(plugins.every((owner) => owner.completed == 0), isTrue);
  });

  test('waiting peers stay ahead of replacements and new grants', () async {
    final owners = WorkspaceOwners((_) {});
    addTearDown(owners.dispose);
    final plugins = List.generate(5, (i) => _Owner(2 * i));
    plugins.forEach(owners.add);
    final [first, removed, replaced, regranted, waiting] = plugins;
    await interruptAfter(
      owners,
      first,
      background: true,
      whileWaiting: () {
        removed.replace('');
        owners.releaseUnused({});
        replaced.replace('example.next');
        regranted.allowTray(false);
        regranted.allowTray(true);
        waiting.allowTray(true);
      },
    );
    await interruptAfter(owners, waiting, background: true);
    await owners.sync(background: true, currentRound: () => true);
    expect(plugins.map((owner) => owner.completed), [1, 0, 1, 1, 1]);
    for (final owner in [first, replaced, regranted, waiting]) {
      owner.allowTray(false);
    }
    expect(owners.hasWork(background: true), isFalse);
    await owners.sync(background: true, currentRound: () => true);
    regranted.allowTray(true);
    await interruptAfter(owners, regranted, background: true);
  });

  test('a busy owner keeps its place until it can take a turn', () async {
    final owners = WorkspaceOwners((_) {});
    addTearDown(owners.dispose);
    final first = _Owner(0), second = _Owner(2);
    owners
      ..add(first)
      ..add(second);
    first.runtime.busy = true;
    await interruptAfter(owners, second, background: false);
    first.runtime.busy = false;
    await interruptAfter(owners, first, background: false);
    expect([first.visits, second.visits], [1, 1]);
  });

  testWidgets(
    'a schedule edit during a shared rest preserves queued owners and rechecks grants',
    (tester) async {
      final scheduler = WorkspaceSync(tester.binding.clock.stopwatch());
      final owners = WorkspaceOwners((_) {});
      addTearDown(owners.dispose);
      addTearDown(scheduler.stop);
      final first = _Owner(0)..waiting = Completer<void>();
      final revoked = _Owner(2);
      final next = _Owner(4);
      owners
        ..add(first)
        ..add(revoked)
        ..add(next);
      scheduler.start(
        background: true,
        sync: (current) => owners.sync(
          background: true,
          currentRound: current,
          restIfDue: scheduler.restIfDue,
        ),
      );
      await tester.pump(const Duration(seconds: 45));
      first.waiting!.complete();
      await tester.pump(const Duration(milliseconds: 999));
      expect([first.completed, revoked.visits, next.visits], [1, 0, 0]);
      scheduler.intervals = PollingSettings({
        PollPeriod.workspaceBackground: 15,
      }).workspaces;
      revoked.allowTray(false);
      revoked.allowTray(true);
      await tester.pump(const Duration(milliseconds: 1));
      expect([first.completed, revoked.visits, next.visits], [1, 0, 1]);
      await tester.pump(const Duration(seconds: 14));
      expect([first.completed, revoked.visits, next.visits], [1, 0, 1]);
      await tester.pump(const Duration(seconds: 1));
      expect([first.completed, revoked.visits, next.visits], [2, 1, 2]);
      scheduler.stop();
    },
  );

  testWidgets('a focus change interrupts a rest without replaying its queue', (
    tester,
  ) async {
    final scheduler = WorkspaceSync(tester.binding.clock.stopwatch());
    final owners = WorkspaceOwners((_) {});
    addTearDown(owners.dispose);
    addTearDown(scheduler.stop);
    final first = _Owner(0)..waiting = Completer<void>();
    final second = _Owner(2);
    owners
      ..add(first)
      ..add(second);
    scheduler.start(
      background: false,
      sync: (current) => owners.sync(
        background: false,
        currentRound: current,
        restIfDue: scheduler.restIfDue,
      ),
    );
    await tester.pump(const Duration(seconds: 18));
    first.waiting!.complete();
    await tester.pump();
    expect(first.completed, 1);
    expect(second.visits, 0);
    scheduler.start(
      background: true,
      sync: (current) => owners.sync(
        background: true,
        currentRound: current,
        restIfDue: scheduler.restIfDue,
      ),
    );
    await tester.pump(const Duration(seconds: 29));
    expect(second.visits, 0);
    await tester.pump(const Duration(seconds: 1));
    expect([first.completed, second.completed], [2, 1]);
    scheduler.stop();
  });

  test('reclaiming idle peers detaches their shared runtime listeners', () {
    final runtime = _Runtime();
    final main = ClientBridge(connection: runtime);
    final owners = WorkspaceOwners((_) {})..add(main);
    addTearDown(owners.dispose);
    final peers = List.generate(512, (_) => ClientBridge.forWindow(main));
    peers.forEach(owners.add);
    final snapshot = owners.all;
    owners.releaseUnused({peers.first, peers.last});
    expect(snapshot.length, 513);
    expect(owners.all, [main, peers.first, peers.last]);
    final generations = [for (final peer in peers) peer.widgetGeneration];
    runtime.disconnect();
    for (final (index, peer) in peers.indexed) {
      final retained = peer == peers.first || peer == peers.last;
      expect(peer.widgetGeneration, generations[index] + (retained ? 1 : 0));
    }
  });

  test(
    'an available owner is selected without probing assigned workspaces',
    () {
      final owners = WorkspaceOwners((_) {});
      addTearDown(owners.dispose);
      final assigned = List.generate(512, _Owner.new);
      assigned.forEach(owners.add);
      final snapshot = owners.all;
      final free = _Owner(512)..replace('');
      owners.add(free);
      expect(snapshot.length, 512);
      expect(owners.all.length, 513);
      var probes = 0;
      bool accepts(ClientBridge candidate) {
        probes++;
        return true;
      }

      expect(owners.availableWhere(accepts), same(free));
      expect(probes, 1);
      free.replace('example.reused');
      expect(owners.availableWhere(accepts), isNull);
      expect(probes, 1);
      assigned.first.replace('');
      expect(owners.availableWhere(accepts), same(assigned.first));
      expect(owners.availableWhere((_) => false), isNull);
    },
  );

  test('a new grant cannot revive a pending or queued tray sync', () async {
    final owners = WorkspaceOwners((_) {});
    addTearDown(owners.dispose);
    final first = _Owner(0)..waiting = Completer<void>();
    final second = _Owner(2);
    final unchanged = _Owner(4);
    owners
      ..add(first)
      ..add(second)
      ..add(unchanged);
    final sync = owners.sync(background: true, currentRound: () => true);
    for (final owner in [first, second]) {
      owner.allowTray(false);
      owner.allowTray(true);
    }
    unchanged.allowTray(true);
    first.waiting!.complete();
    await sync;
    expect([first.completed, second.visits, unchanged.completed], [0, 0, 1]);
    await owners.sync(background: true, currentRound: () => true);
    expect([first.completed, second.completed, unchanged.completed], [1, 1, 2]);
  });

  test(
    'disposing owners retires an active sync and its queued siblings',
    () async {
      final owners = WorkspaceOwners((_) {});
      final first = _Owner(0)..waiting = Completer<void>();
      final second = _Owner(2);
      owners
        ..add(first)
        ..add(second);
      final sync = owners.sync(background: false, currentRound: () => true);
      owners.dispose();
      first.waiting!.complete();
      await sync;
      expect([first.completed, second.visits], [0, 0]);
    },
  );

  test(
    'a hidden round visits only eligible workspaces and never rescans siblings',
    () async {
      var changes = 0, builds = 0;
      final owners = WorkspaceOwners((_) => changes++)..setHidden(true);
      addTearDown(owners.dispose);
      owners.addListener(() => builds++);
      final plugins = List.generate(512, _Owner.new);
      plugins.forEach(owners.add);
      for (var i = 0; i < 128; i++) {
        plugins.first.replace('example.replaced$i');
      }
      expect(changes, 128);
      expect(builds, 0);
      expect(owners.forPlugin('example.p0'), isNull);
      expect(owners.forPlugin('example.replaced127'), same(plugins.first));
      await owners.sync(background: true, currentRound: () => true);
      expect(plugins.where((owner) => owner.visits == 1).length, 256);
      expect(
        plugins
            .where((owner) => owner.visits == 0)
            .every((owner) => !owner.tray),
        isTrue,
      );
      expect(plugins.skip(1).every((owner) => owner.checks == 1), isTrue);
      owners.setHidden(false);
      plugins.last.replace('example.visible');
      expect(builds, 1);
    },
  );

  test(
    'serial rounds exclude new and replaced workspaces and stop on mode change',
    () async {
      final owners = WorkspaceOwners((_) {});
      addTearDown(owners.dispose);
      final first = _Owner(0)..waiting = Completer<void>();
      final second = _Owner(2);
      final third = _Owner(4);
      owners
        ..add(first)
        ..add(second);
      var active = true;
      final round = owners.sync(background: true, currentRound: () => active);
      expect(first.visits, 1);
      expect(second.visits, 0);
      owners.add(third);
      second.replace('example.replaced');
      first.waiting!.complete();
      await round;
      expect([second.visits, third.visits], [0, 0]);
      first.waiting = Completer<void>();
      final cancelled = owners.sync(
        background: false,
        currentRound: () => active,
      );
      active = false;
      first.waiting!.complete();
      await cancelled;
      expect([second.visits, third.visits], [0, 0]);
      await owners.sync(background: false, currentRound: () => true);
      expect([first.visits, second.visits, third.visits], [3, 1, 1]);
    },
  );
}
