import 'dart:async';
import 'dart:io';
import 'dart:ui' show Locale;

import 'package:ekdys_client/bridge/network_policy.dart';
import 'package:ekdys_client/desktop_tray.dart';
import 'package:ekdys_client/media_playback.dart';
import 'package:ekdys_client/platform/attachment_picker.dart';
import 'package:ekdys_client/platform/file_drop.dart';
import 'package:ekdys_client/platform/media_player.dart';
import 'package:ekdys_client/platform/plugin_file_picker.dart';
import 'package:ekdys_client/platform/reviewed_file.dart';
import 'package:ekdys_client/platform/server_profile_platform.dart';
import 'package:ekdys_client/platform/sidebar_titlebar.dart';
import 'package:ekdys_client/platform/workspace_window.dart';
import 'package:ekdys_client/strings.dart';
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

  test(
    'optional capabilities ignore unrelated values and platform failures',
    () async {
      const client = MethodChannel('app.ekdys/client');
      const server = MethodChannel('app.ekdys/server-profile');
      const window = MethodChannel('app.ekdys/workspace-window');
      final windows = WorkspaceWindow((_) {});
      addTearDown(windows.dispose);
      for (final channel in [client, server, window]) {
        addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      }
      for (final failRead in [false, true]) {
        for (final channel in [client, server, window]) {
          messenger.setMockMethodCallHandler(channel, (_) async {
            if (failRead) throw PlatformException(code: 'unavailable');
            return ['unexpected'];
          });
        }
        expect(await windows.available(), isFalse);
        expect(await ServerProfilePlatform.available(), isFalse);
        expect(await ReviewAccess.detect(), isNull);
        expect(await pluginDirectorySelection(), isNull);
        expect(await AttachmentClipboard.detect(), isNull);
      }
    },
  );

  test(
    'a late window is released without displacing the new window owner',
    () async {
      const channel = MethodChannel('app.ekdys/workspace-window');
      final opened = Completer<int>();
      final closed = <int>[];
      final events = <int>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        switch (call.method) {
          case 'open':
            return opened.future;
          case 'close':
            closed.add(call.arguments as int);
            return null;
          default:
            fail('expired window sent ${call.method}');
        }
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final old = WorkspaceWindow((_) => fail('old window received event'));
      final pending = old.open('First');
      final current = WorkspaceWindow(events.add);
      addTearDown(current.dispose);
      old.dispose();
      opened.complete(17);
      expect(await pending, isNull);
      expect(closed, [17]);
      expect(await old.open('Expired'), isNull);
      await old.focus(17);
      await old.focusMain();
      await send(channel, 'closed', 21);
      expect(events, [21]);
    },
  );

  test(
    'closing a busy tray cannot remove a new tray or reuse its entry',
    () async {
      const channel = MethodChannel('app.ekdys/desktop');
      final pending = Completer<bool>();
      final tokens = <String>[];
      final actions = <String>[];
      final pages = <String>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'configure') {
          final entries = (call.arguments as Map)['entries'] as List;
          tokens.add(entries.single['id'] as String);
          return tokens.length == 1 ? pending.future : true;
        }
        actions.add(call.method);
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      void publish(DesktopTray tray, int id) => tray.update(
        ClientStrings.resolve(const Locale('en')),
        entryLabel: 'Label',
        entryGeneration: id,
        keyboardPresent: false,
      );
      final old = DesktopTray(
        beforeQuit: () async {},
        onOpen: (_) => fail('stale action'),
      );
      publish(old, 1);
      publish(old, 2);
      final closing = old.close();
      final current = DesktopTray(beforeQuit: () async {}, onOpen: pages.add);
      publish(current, 1);
      pending.complete(true);
      await closing;
      expect(old.available, isFalse);
      expect(current.available, isTrue);
      expect(tokens, hasLength(2));
      expect(tokens.first, isNot(tokens.last));
      await send(channel, 'action', tokens.first);
      expect(actions, isEmpty);
      await send(channel, 'action', tokens.last);
      expect(pages, ['plugin']);
      await current.close();
      expect(actions, ['show', 'dispose']);
    },
  );

  for (final action in ['quit', 'settings']) {
    test('tray rechecks ownership after waiting for $action', () async {
      const channel = MethodChannel('app.ekdys/desktop');
      final started = Completer<void>();
      final delayed = Completer<void>();
      Future<void> wait() {
        started.complete();
        return delayed.future;
      }

      messenger.setMockMethodCallHandler(channel, (call) async {
        switch (call.method) {
          case 'configure':
            return true;
          case 'show':
            await wait();
            return null;
          case 'dispose':
            return null;
          default:
            fail('stale operation ${call.method}');
        }
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      DesktopTray create() =>
          DesktopTray(
            beforeQuit: wait,
            onOpen: (_) => fail('opened after replacement'),
          )..update(
            ClientStrings.resolve(const Locale('en')),
            keyboardPresent: false,
          );
      final old = create();
      await Future<void>.delayed(Duration.zero);
      final pending = send(channel, 'action', action);
      await started.future;
      final current = create();
      delayed.complete();
      await pending;
      await old.close();
      expect(current.available, isTrue);
      await current.close();
    });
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
    'a lost sidebar button falls back during a disabled in-flight refresh',
    (tester) async {
      final delayed = Completer<void>();
      final calls = <Object?>[];
      final availability = <bool>[];
      messenger.setMockMethodCallHandler(sidebar, (call) async {
        calls.add(call.arguments);
        if (calls.length == 2) await delayed.future;
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(sidebar, null));
      final current = SidebarTitlebar(
        (_) => fail('disabled'),
        availability.add,
      );
      addTearDown(current.dispose);
      current.update(wide: true, label: 'Hide', hidden: false, enabled: true);
      await tester.pump();
      current.update(wide: true, label: 'Hide', hidden: false, enabled: false);
      await send(sidebar, 'unavailable');
      delayed.complete();
      await tester.pump();
      expect(availability, [true, false]);
      expect(calls, hasLength(3));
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
