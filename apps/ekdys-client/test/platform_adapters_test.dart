import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/bridge/network_policy.dart';
import 'package:ekdys_client/media_playback.dart';
import 'package:ekdys_client/platform/file_drop.dart';
import 'package:ekdys_client/platform/media_player.dart';
import 'package:ekdys_client/platform/sidebar_titlebar.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const sidebar = MethodChannel('app.ekdys/sidebar');
  const drop = MethodChannel('app.ekdys/file-drop');

  Future<void> send(
    MethodChannel channel,
    String action, [
    Object? args,
  ]) async {
    await messenger.handlePlatformMessage(
      channel.name,
      channel.codec.encodeMethodCall(MethodCall(action, args)),
      null,
    );
  }

  test('dotted IPv4 forms are canonical and do not require a socket API', () {
    expect(parseServerIPv4('192.168.1.2'), [192, 168, 1, 2]);
    expect(canonicalServerNetwork('192.168.1.0/24'), '192.168.1.0/24');
    expect(canonicalServerNetwork('192.168.1.3/24'), isNull);
    expect(canonicalServerNetwork('0.0.0.0/0'), '0.0.0.0/0');
    for (final bad in [
      'localhost',
      '127.1',
      '127.0.0.01',
      '127.0.0.-1',
      '1.2.3.256',
      '::1',
      ' 1.2.3.4',
      '',
    ]) {
      expect(parseServerIPv4(bad), isNull, reason: bad);
    }
  });

  testWidgets(
    'sidebar availability is owned by the latest window and stale errors are ignored',
    (tester) async {
      final delayed = Completer<void>();
      final calls = <Object?>[];
      final events = <SidebarAction>[];
      final availability = <bool>[];
      messenger.setMockMethodCallHandler(sidebar, (call) async {
        calls.add(call.arguments);
        if (calls.length == 1) {
          await delayed.future;
          throw PlatformException(code: 'gone');
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(sidebar, null));
      final former = SidebarTitlebar(
        (_) => fail('expired window'),
        (_) => fail('late reply'),
      );
      final current = SidebarTitlebar(events.add, availability.add);
      former.update(wide: true, label: 'First', hidden: false, enabled: true);
      current.update(wide: true, label: 'New', hidden: true, enabled: true);
      former.dispose();
      delayed.complete();
      await tester.pump();
      expect(availability, [true]);
      await send(sidebar, 'toggle');
      expect(events, [SidebarAction.toggle]);
      expect(calls, hasLength(2));
      current.update(wide: true, label: 'New', hidden: true, enabled: false);
      await tester.pump();
      await send(sidebar, 'toggle');
      expect(events, hasLength(1));
      current.dispose();
      expect(calls.last, isNull);
    },
  );

  testWidgets(
    'title bar coalesces refreshes, falls back once and releases its handler',
    (tester) async {
      final delayed = Completer<void>();
      final calls = <Object?>[];
      final availability = <bool>[];
      messenger.setMockMethodCallHandler(sidebar, (call) async {
        calls.add(call.arguments);
        if (calls.length == 1) await delayed.future;
        if (calls.length == 2) throw PlatformException(code: 'unavailable');
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(sidebar, null));
      final current = SidebarTitlebar(
        (_) => fail('disabled'),
        availability.add,
      );
      for (final label in ['First', 'Second', 'Final']) {
        current.update(wide: true, label: label, hidden: false, enabled: true);
      }
      expect(calls, hasLength(1));
      delayed.complete();
      await tester.pump();
      expect(availability, [true, false]);
      expect((calls[1] as Map)['label'], 'Final');
      expect(calls.last, isNull);
      current.update(wide: true, label: 'Unused', hidden: true, enabled: true);
      expect(calls, hasLength(3));
      current.dispose();
      expect(calls, hasLength(3));
    },
  );

  testWidgets(
    'file drops share one capability check and revalidate the view and target at delivery',
    (tester) async {
      var probes = 0;
      final regions = <int, String>{};
      final delivered = <String>[];
      final pending = Completer<void>();
      messenger.setMockMethodCallHandler(drop, (call) async {
        if (call.method == 'payload') {
          probes++;
          return 'path';
        }
        final args = call.arguments as List;
        final id = args.first as int;
        if (args.length == 1) {
          regions.remove(id);
        } else {
          regions[id] = args[1] as String;
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(drop, null));
      FileDropRegion? region = (
        view: 1,
        kind: FileDropKind.theme,
        rect: const Rect.fromLTWH(0, 0, 90, 40),
      );
      FileDropRegistration connect() => FileDropRegistration(
        region: () => region,
        highlight: (_) {},
        onData: (_, _) => fail('incorrect delivery mode'),
        onPath: (path, _) async {
          delivered.add(path);
          await pending.future;
        },
      );
      final first = connect();
      final second = connect();
      final expired = connect()..dispose();
      expect(await Future.wait([first.ready, second.ready, expired.ready]), [
        true,
        true,
        false,
      ]);
      expect(probes, 1);
      first.update();
      second.update();
      expect(regions, hasLength(2));
      final id = regions.keys.first;
      second.dispose();
      final path = File('themes/tidal.json').absolute.path;
      Future<void> deliver(int target, String file) =>
          send(drop, 'drop', {'id': target, 'path': file, 'directory': false});
      await deliver(id, 'relative.json');
      await deliver(id, '$path\u0000');
      region = (view: 2, kind: FileDropKind.theme, rect: region.rect);
      await deliver(id, path);
      first.update();
      await deliver(id, path);
      expect(delivered, isEmpty);
      final current = regions.keys.single;
      expect(current, isNot(id));
      final result = deliver(current, path);
      await tester.pump();
      await deliver(current, path);
      expect(delivered, [path]);
      pending.complete();
      await result;
      region = null;
      await deliver(current, path);
      expect(delivered, [path]);
      first.dispose();
      expect(regions, isEmpty);
      final fresh = connect();
      expect(await fresh.ready, isTrue);
      fresh.dispose();
      expect(probes, 2);
    },
  );

  testWidgets(
    'an abandoned probe cannot block a new window or change its payload',
    (tester) async {
      final old = Completer<String>();
      var probes = 0;
      messenger.setMockMethodCallHandler(drop, (call) async {
        expect(call.method, 'payload');
        if (++probes == 1) return old.future;
        return 'files';
      });
      addTearDown(() => messenger.setMockMethodCallHandler(drop, null));
      FileDropRegistration register() => FileDropRegistration(
        region: () => null,
        highlight: (_) {},
        onData: (_, _) {},
        onPath: (_, _) {},
      );
      final abandoned = register()..dispose();
      final current = register();
      addTearDown(current.dispose);
      expect(await current.ready, isTrue);
      old.complete('path');
      expect(await abandoned.ready, isFalse);
      expect(current.paths, isFalse);
      expect(probes, 2);
    },
  );

  testWidgets(
    'malformed or late player replies cannot resume a released player',
    (tester) async {
      const channel = MethodChannel('app.ekdys/media/18101');
      final player = NativeMediaPlayer(
        18101,
        timeout: const Duration(milliseconds: 50),
      );
      final delayed = Completer<Object?>();
      final calls = <String>[];
      Object? state;
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add(call.method);
        return call.method == 'dispose' ? null : state;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final rejected = throwsA(isA<PlaybackFailure>());
      state = {'status': 'loading'};
      expect(await player.request(PlaybackCommand.state), isNull);
      state = {
        'status': 'ready',
        'duration': 100,
        'position': 101,
        'playing': false,
      };
      await expectLater(player.request(PlaybackCommand.state), rejected);
      await expectLater(player.request(PlaybackCommand.seek), rejected);
      expect(calls, hasLength(2));
      state = delayed.future;
      final timedOut = expectLater(
        player.request(PlaybackCommand.state),
        rejected,
      );
      await tester.pump(const Duration(milliseconds: 60));
      await timedOut;
      final late = expectLater(player.request(PlaybackCommand.play), rejected);
      await player.close();
      await player.close();
      delayed.complete({
        'status': 'ready',
        'duration': 100,
        'position': 0,
        'playing': true,
      });
      await late;
      expect(calls.where((call) => call == 'dispose'), hasLength(1));
    },
  );
}
