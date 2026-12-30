import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' show Locale;

import 'package:ekdys_client/account/account_action.dart';
import 'package:ekdys_client/bridge/network_policy.dart';
import 'package:ekdys_client/build_info.dart';
import 'package:ekdys_client/desktop_tray.dart';
import 'package:ekdys_client/media_playback.dart';
import 'package:ekdys_client/platform/attachment_picker.dart';
import 'package:ekdys_client/platform/file_drop.dart';
import 'package:ekdys_client/platform/media_player.dart';
import 'package:ekdys_client/platform/plugin_file_picker.dart';
import 'package:ekdys_client/platform/reviewed_file.dart';
import 'package:ekdys_client/platform/selected_file.dart';
import 'package:ekdys_client/platform/server_profile_platform.dart';
import 'package:ekdys_client/platform/sidebar_titlebar.dart';
import 'package:ekdys_client/platform/workspace_window.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:ekdys_client/repository.dart';
import 'package:ekdys_client/strings.dart';
import 'package:flutter/foundation.dart' show FlutterError, FlutterErrorDetails;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const sidebar = MethodChannel('app.ekdys/sidebar');
  const drop = MethodChannel('app.ekdys/file-drop');

  List<FlutterErrorDetails> captureCleanupErrors() {
    final previous = FlutterError.onError;
    final errors = <FlutterErrorDetails>[];
    FlutterError.onError = errors.add;
    addTearDown(() => FlutterError.onError = previous);
    return errors;
  }

  test('repository links keep the original HTTPS path and remove release selectors', () {
    const home = 'https://git.example.org/team/Backend_ui-1.2';
    for (final address in [home, '$home#release=ui-1']) {
      expect(RepositoryHomepage.fromPlugin(address)?.uri.toString(), home);
    }
    expect(
      RepositoryHomepage.client.uri.toString(),
      'https://github.com/verloren-droom/Ekdys',
    );
    for (final value in [
      null,
      'file:///tmp/plugin',
      'http://git.example.org/team/plugin',
      'https://git.example.org',
      'https://git.example.org:443/team/plugin',
      'https://user@git.example.org/team/plugin',
      'https://git.example.org/team/../plugin',
      'https://git.example.org/team/%2e%2e/plugin',
      'https://git.example.org/team//plugin',
      'https://git.example.org/team/plugin?name=other',
      r'https://git.example.org/team\plugin',
    ]) {
      expect(RepositoryHomepage.fromPlugin(value), isNull, reason: value);
    }
  });

  test(
    'build metadata binds the client and bundled CLI to the installed target',
    () {
      for (final target in [
        'aarch64-apple-darwin',
        'x86_64-apple-darwin',
        'aarch64-linux-android',
        'x86_64-unknown-linux-gnu',
        'aarch64-unknown-linux-gnu',
        'x86_64-pc-windows-msvc',
        'aarch64-apple-ios',
      ]) {
        String metadata(String? cli) => jsonEncode({
          'client': {'target': target, 'version': '0.1.1'},
          if (cli != null)
            'cli': {
              'target': cli,
              'version': '0.1.1',
              'flavor': 'test',
              'sha256': {'ekdys-cli': 'a' * 64},
            },
        });
        final info = ClientBuildInfo.parse(metadata(target), target);
        expect(info.target, target);
        expect(info.cli?.target, target);
        expect(ClientBuildInfo.parse(metadata(null), target).cli, isNull);
        expect(ClientBuildInfo.parse(metadata('other'), target).cli, isNull);
        for (final installed in [null, 'other']) {
          final unknown = ClientBuildInfo.parse(metadata(target), installed);
          expect(unknown.version, '0.1.1');
          expect(unknown.target, isNull);
          expect(unknown.cli, isNull);
        }
      }
    },
  );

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
        expect(await ServerProfilePlatform.detect(), isNull);
        expect(await ReviewAccess.detect(), isNull);
        expect(await pluginDirectorySelection(), isNull);
        expect(await AttachmentClipboard.detect(), isNull);
      }
    },
  );

  test(
    'a late document selection releases its grant before returning',
    () async {
      const channel = MethodChannel('app.ekdys/client');
      var current = true;
      final events = <String>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        events.add(call.method);
        if (call.method == 'chooseReviewedDocument') {
          current = false;
          return {
            'name': 'late.txt',
            'data': Uint8List.fromList([1]),
            'token': 'grant',
            'revision': 'before',
          };
        }
        expect(call.method, 'releaseReviewedDocument');
        expect(call.arguments, 'grant');
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      expect(await ReviewAccess.inPlace.choose(() => current), isNull);
      expect(await ReviewAccess.copy.choose(() => current), isNull);
      expect(events, ['chooseReviewedDocument', 'releaseReviewedDocument']);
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

  test('window titles validate before the host can truncate them', () async {
    const channel = MethodChannel('app.ekdys/workspace-window');
    final window = WorkspaceWindow((_) {});
    addTearDown(window.dispose);
    final titles = <String>[];
    messenger.setMockMethodCallHandler(channel, (call) async {
      expect(call.method, 'open');
      titles.add(call.arguments as String);
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final title = '本地化工作区名称' * 32;
    for (final value in ['', 'invalid\u0000title', title]) {
      await window.open(value);
    }
    expect(titles, [title]);
  });

  test(
    'a shared window close reports one redacted failure and drains',
    () async {
      const channel = MethodChannel('app.ekdys/workspace-window');
      final errors = captureCleanupErrors();
      final window = WorkspaceWindow((_) {});
      addTearDown(window.dispose);
      final requests = <int>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        expect(call.method, 'close');
        requests.add(call.arguments as int);
        if (call.arguments == 23) {
          throw PlatformException(code: 'failed', message: 'private title');
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final closing = window.close(23);
      expect(window.close(23), same(closing));
      await window.shutdown([23, 24]);
      expect(requests, [23, 24]);
      expect(window.closing, isFalse);
      expect(
        errors.single.exceptionAsString(),
        contains('workspace_close_failed'),
      );
      expect(
        errors.single.exceptionAsString(),
        isNot(contains('private title')),
      );
      expect(errors.single.stack, isNotNull);
    },
  );

  test('the panel connection takes precedence over a late tray menu', () async {
    const channel = MethodChannel('app.ekdys/desktop');
    final menu = Completer<bool>();
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'configure') return menu.future;
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final changes = <bool>[];
    late final DesktopTray tray;
    tray = DesktopTray(
      beforeQuit: () async {},
      onOpen: (_) {},
      onAvailabilityChanged: () => changes.add(tray.available),
    );
    addTearDown(tray.close);
    tray.update(
      ClientStrings.resolve(const Locale('en')),
      keyboardPresent: false,
    );
    await Future<void>.delayed(Duration.zero);
    Future<void> connected(bool value) =>
        send(channel, 'trayAvailabilityChanged', value);
    await connected(true);
    await connected(false);
    menu.complete(true);
    await Future<void>.delayed(Duration.zero);
    expect(tray.available, isFalse);
    await connected(true);
    await connected(true);
    expect(tray.available, isTrue);
    expect(changes, [true, false, true]);
  });

  test(
    'tray account clicks expire before and during window restoration',
    () async {
      const channel = MethodChannel('app.ekdys/desktop');
      final menus = <Map>[];
      final pages = <String>[];
      var shows = 0;
      Completer<void>? delayed;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'configure') {
          menus.add(call.arguments as Map);
          return true;
        }
        if (call.method == 'show') {
          shows++;
          await delayed?.future;
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final tray = DesktopTray(beforeQuit: () async {}, onOpen: pages.add);
      addTearDown(tray.close);
      Future<void> publish(int session) async {
        tray.update(
          ClientStrings.resolve(const Locale('en')),
          accountAction: AccountAction.signOut,
          accountSession: session,
          keyboardPresent: false,
        );
        await Future<void>.delayed(Duration.zero);
      }

      await publish(1);
      final first = menus.single;
      await publish(2);
      await send(channel, 'action', first['accountActionId']);
      expect(
        shows,
        0,
        reason: 'an old account click must not restore the window',
      );
      await send(channel, 'action', first['switchAccountId']);
      expect(shows, 0);
      expect(pages, isEmpty);
      await publish(2);
      expect(menus, hasLength(2));

      delayed = Completer<void>();
      final pending = send(channel, 'action', menus.last['switchAccountId']);
      await Future<void>.delayed(Duration.zero);
      expect(shows, 1);
      await publish(3);
      delayed.complete();
      await pending;
      expect(pages, isEmpty);
      await send(channel, 'action', menus.last['switchAccountId']);
      await send(channel, 'action', menus.last['accountActionId']);
      expect(pages, ['switchAccount', 'account']);
    },
  );

  test(
    'tray clicks expire on workspace replacement and panel reconnect',
    () async {
      const channel = MethodChannel('app.ekdys/desktop');
      final pages = <String>[];
      final tokens = <String>[];
      final showing = Completer<void>();
      final shown = Completer<void>();
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'configure') {
          final entries = (call.arguments as Map)['entries'] as List;
          tokens.add(entries.single['id'] as String);
          return true;
        }
        if (call.method == 'show' && !showing.isCompleted) {
          showing.complete();
          await shown.future;
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final tray = DesktopTray(beforeQuit: () async {}, onOpen: pages.add);
      addTearDown(tray.close);
      for (final owner in [Object(), Object()]) {
        tray.update(
          ClientStrings.resolve(const Locale('en')),
          entry: (owner: owner, generation: 1, label: 'Messages'),
          keyboardPresent: false,
        );
        await Future<void>.delayed(Duration.zero);
      }
      expect(tokens, hasLength(2));
      expect(tokens.last, isNot(tokens.first));
      await send(channel, 'action', tokens.first);
      expect(showing.isCompleted, isFalse);
      final pending = send(channel, 'action', tokens.last);
      await showing.future;
      await send(channel, 'trayAvailabilityChanged', false);
      await send(channel, 'trayAvailabilityChanged', true);
      shown.complete();
      await pending;
      expect(pages, isEmpty);
      await send(channel, 'action', tokens.last);
      expect(pages, ['plugin']);
    },
  );

  test(
    'closing a busy tray cannot remove a new tray or reuse its entry',
    () async {
      const channel = MethodChannel('app.ekdys/desktop');
      final pending = Completer<bool>();
      final tokens = <String>[];
      final accountTokens = <String>[];
      final actions = <String>[];
      final pages = <String>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'configure') {
          final menu = call.arguments as Map;
          accountTokens.add(menu['accountActionId'] as String);
          final entries = menu['entries'] as List;
          tokens.add(entries.single['id'] as String);
          return tokens.length == 1 ? pending.future : true;
        }
        actions.add(call.method);
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      void publish(DesktopTray tray, int id) => tray.update(
        ClientStrings.resolve(const Locale('en')),
        entry: (owner: tray, generation: id, label: 'Label'),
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
      await send(channel, 'action', accountTokens.first);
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
        onDropped: (file) async {
          delivered.add(file.path!);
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

  testWidgets('a hidden target cannot reclaim an old drop after returning', (
    tester,
  ) async {
    const region = (
      view: 1,
      kind: FileDropKind.theme,
      rect: Rect.fromLTWH(0, 0, 80, 48),
    );
    var visible = true;
    var received = 0;
    late int id;
    messenger.setMockMethodCallHandler(drop, (call) async {
      if (call.method == 'payload') return 'files';
      if (call.arguments.length > 1) id = call.arguments[0] as int;
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(drop, null));
    final target = FileDropRegistration(
      region: () => visible ? region : null,
      highlight: (_) {},
      onDropped: (_) {
        received++;
      },
    );
    addTearDown(target.dispose);
    expect(await target.ready, isTrue);
    target.update();
    final previous = id;
    visible = false;
    target.update();
    visible = true;
    target.update();
    await send(drop, 'drop', {
      'id': previous,
      'files': {'file': Uint8List(1)},
    });
    expect(received, 0);
    await send(drop, 'drop', {
      'id': id,
      'files': {'file': Uint8List(1)},
    });
    expect(received, 1);
  });

  testWidgets('a highlight callback can retire a target before delivery', (
    tester,
  ) async {
    late int id;
    var received = 0;
    messenger.setMockMethodCallHandler(drop, (call) async {
      if (call.method == 'payload') return 'files';
      if (call.arguments.length > 1) id = call.arguments[0] as int;
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(drop, null));
    late final FileDropRegistration target;
    target = FileDropRegistration(
      region: () => (
        view: 1,
        kind: FileDropKind.plugin,
        rect: const Rect.fromLTWH(0, 0, 80, 48),
      ),
      highlight: (_) => target.dispose(),
      onDropped: (_) {
        received++;
      },
    );
    addTearDown(target.dispose);
    expect(await target.ready, isTrue);
    target.update();
    final encoded = drop.codec.encodeMethodCall(
      MethodCall('drop', {
        'id': id,
        'files': {
          'archive': Uint8List.fromList([2]),
        },
      }),
    );
    final buffer = drop.codec
        .decodeMethodCall(encoded)
        .arguments['files']['archive'];
    await messenger.handlePlatformMessage(drop.name, encoded, null);
    expect(received, 0);
    expect(buffer, [0]);
  });

  testWidgets('highlight callbacks can remove other live regions', (
    tester,
  ) async {
    final ids = <int>[];
    messenger.setMockMethodCallHandler(drop, (call) async {
      if (call.method == 'payload') return 'files';
      if (call.arguments.length > 1) ids.add(call.arguments[0] as int);
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(drop, null));
    FileDropRegistration register(void Function(bool) highlight) =>
        FileDropRegistration(
          region: () => (
            view: 1,
            kind: FileDropKind.plugin,
            rect: const Rect.fromLTWH(0, 0, 80, 48),
          ),
          highlight: highlight,
          onDropped: (_) {},
        );
    late FileDropRegistration second;
    final first = register((_) => second.dispose());
    second = register((_) => fail('retired callback'));
    final visible = <bool>[];
    final third = register(visible.add);
    for (final registration in [first, second, third]) {
      addTearDown(registration.dispose);
      expect(await registration.ready, isTrue);
      registration.update();
    }
    await send(drop, 'highlights', ids);
    expect(visible, [true]);
    expect(second.connected, isFalse);
  });

  testWidgets('rejected drops clear only their own file buffers', (
    tester,
  ) async {
    late int target;
    final pending = Completer<void>();
    final deliveries = <Uint8List>[];
    messenger.setMockMethodCallHandler(drop, (call) async {
      if (call.method == 'payload') return 'files';
      target = call.arguments[0] as int;
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(drop, null));
    final registration = FileDropRegistration(
      region: () => (
        view: 1,
        kind: FileDropKind.plugin,
        rect: const Rect.fromLTWH(0, 0, 80, 48),
      ),
      highlight: (_) {},
      onDropped: (file) async {
        final selected = localPluginDrop(file);
        await selected.withPackage((input) async {
          deliveries.add(input.buffers.last);
          await pending.future;
        }, current: () => true);
      },
    );
    addTearDown(registration.dispose);
    expect(await registration.ready, isTrue);
    registration.update();
    await tester.pump();
    Future<void> reject(int id) async {
      final encoded = drop.codec.encodeMethodCall(
        MethodCall('drop', {
          'id': id,
          'files': {
            'manifest': Uint8List.fromList([3]),
            'source': Uint8List.fromList([4, 5]),
          },
        }),
      );
      final files =
          drop.codec.decodeMethodCall(encoded).arguments['files'] as Map;
      await messenger.handlePlatformMessage(drop.name, encoded, null);
      expect(files['manifest'], [0]);
      expect(files['source'], [0, 0]);
    }

    final accepted = send(drop, 'drop', {
      'id': target,
      'files': {
        'manifest': Uint8List.fromList([9]),
        'source': Uint8List.fromList([1, 2]),
      },
    });
    await tester.pump();
    await reject(target);
    await reject(target + 1);
    expect(deliveries.single, [1, 2]);
    pending.complete();
    await accepted;
    expect(deliveries.single, [0, 0]);
  });

  testWidgets(
    'a claimed buffer outlives the callback while unclaimed buffers are cleared',
    (tester) async {
      late int target;
      messenger.setMockMethodCallHandler(drop, (call) async {
        if (call.method == 'payload') return 'files';
        target = call.arguments[0] as int;
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(drop, null));
      for (final kind in [
        FileDropKind.theme,
        FileDropKind.serverProfile,
        FileDropKind.attachment,
      ]) {
        final finish = Completer<void>();
        late Uint8List received;
        final registration = FileDropRegistration(
          region: () =>
              (view: 1, kind: kind, rect: const Rect.fromLTWH(0, 0, 80, 48)),
          highlight: (_) {},
          onDropped: (file) async {
            if (kind == FileDropKind.attachment) {
              expect(file.takeBytes(), orderedEquals(received));
              expect(file.takeFiles(), isNull);
            }
            await finish.future;
          },
        );
        expect(await registration.ready, isTrue);
        registration.update();
        await tester.pump();
        final encoded = drop.codec.encodeMethodCall(
          MethodCall('drop', {
            'id': target,
            'files': {
              'file': Uint8List.fromList([5, 6]),
            },
          }),
        );
        received =
            drop.codec.decodeMethodCall(encoded).arguments['files']['file']
                as Uint8List;
        final delivery = messenger.handlePlatformMessage(
          drop.name,
          encoded,
          null,
        );
        await tester.pump();
        registration.dispose();
        expect(received, [5, 6]);
        finish.complete();
        await delivery;
        expect(received, kind == FileDropKind.attachment ? [5, 6] : [0, 0]);
        clearSelectedBytes(received);
      }
    },
  );

  test(
    'a late folder result cannot cancel or claim the next plugin selection',
    () async {
      const channel = MethodChannel('app.ekdys/client');
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final requests = <int, Completer<Object?>>{};
      final cancelled = <int>[];
      final released = <int>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'cancelLocalPluginSelection') {
          cancelled.add(call.arguments as int);
          return null;
        }
        if (call.method == 'releasePluginInput') {
          released.add(call.arguments as int);
          return null;
        }
        expect(call.method, 'selectLocalPluginFolder');
        final fields = call.arguments as Map;
        expect(fields['timeoutMs'], selectedFileReadBudget.inMilliseconds);
        final request = Completer<Object?>();
        requests[fields['selection'] as int] = request;
        return request.future;
      });
      final picker = PluginFilePicker();
      final first = picker.pick(current: () => true, folder: true);
      picker.cancel();
      picker.cancel();
      final second = picker.pick(current: () => true, folder: true);
      expect(requests, hasLength(2));
      expect(cancelled, [requests.keys.first]);
      expect(await first.timeout(const Duration(seconds: 1)), isNull);
      requests.values.first.complete({
        'name': 'first',
        'files': {'pluginInput': 42, 'archiveBytes': 1},
      });
      await Future<void>.delayed(Duration.zero);
      expect(released, [42]);
      requests.values.last.complete({
        'name': 'second',
        'files': {'manifest': Uint8List(1), 'source': Uint8List(1)},
      });
      final result = await second;
      expect(result?.name, 'second');
      result?.clear();
      picker.cancel();
      expect(cancelled, [requests.keys.first]);
    },
  );

  test('a cancelled picker reports only actual cleanup failures', () async {
    const channel = MethodChannel('app.ekdys/client');
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final errors = captureCleanupErrors();
    for (final error in [
      MissingPluginException(),
      PlatformException(code: 'document_picker_cancelled'),
      PlatformException(code: 'cancel_failed', message: 'private path'),
    ]) {
      final request = Completer<Object?>();
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'selectLocalPlugin') return request.future;
        expect(call.method, 'cancelLocalPluginSelection');
        throw error;
      });
      final picker = PluginFilePicker();
      final result = picker.pick(current: () => true);
      picker.cancel();
      request.completeError(
        PlatformException(code: 'document_picker_cancelled'),
      );
      expect(await result, isNull);
      await Future<void>.delayed(Duration.zero);
    }
    expect(errors, hasLength(1));
    expect(
      errors.single.exceptionAsString(),
      contains('plugin_picker_cancel_failed'),
    );
    expect(errors.single.toString(), isNot(contains('private path')));
    expect(errors.single.stack, isNotNull);
  });

  test('an expired plugin picker never opens a fallback or delivers a late package', () async {
    const channel = MethodChannel('app.ekdys/client');
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    var active = false;
    var calls = 0;
    messenger.setMockMethodCallHandler(channel, (call) async {
      active = false;
      if (++calls == 1) throw MissingPluginException();
      return {
        'name': 'fixture.tgz',
        'files': {
          'archive': Uint8List.fromList([5]),
        },
      };
    });
    Future<LocalPluginSelection?> pick() =>
        PluginFilePicker().pick(current: () => active);
    expect(await pick(), isNull);
    expect(calls, 0);
    active = true;
    expect(await pick(), isNull);
    active = true;
    expect(
      await PluginFilePicker().pick(folder: true, current: () => active),
      isNull,
    );
    expect(calls, 2);
  });

  test('a plugin picker only reports stable failures and does not reopen after refusal', () async {
    const channel = MethodChannel('app.ekdys/client');
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final results = <Object?>[
      null,
      PlatformException(code: 'picker_denied', message: 'private path'),
      PlatformException(code: 'package_unreadable'),
      {'name': 'fixture', 'files': Uint8List(1)},
    ];
    messenger.setMockMethodCallHandler(channel, (call) async {
      final next = results.removeAt(0);
      if (next is PlatformException) throw next;
      return next;
    });
    Future<LocalPluginSelection?> pick() =>
        PluginFilePicker().pick(current: () => true);
    expect(await pick(), isNull);
    await expectLater(pick(), throwsA(isA<SelectionFailure>()));
    await expectLater(
      pick(),
      throwsA(
        isA<FormatException>().having(
          (e) => e.message,
          'code',
          'package_unreadable',
        ),
      ),
    );
    await expectLater(pick(), throwsFormatException);
    expect(results, isEmpty);
  });

  test(
    'closing a plugin path retires directories and unopened archives',
    () async {
      final directory = await Directory.systemTemp.createTemp('ekdys-package-');
      addTearDown(() => directory.delete(recursive: true));
      final archive = File(
        '${directory.path}${Platform.pathSeparator}fixture.tgz',
      );
      await archive.writeAsBytes([1, 2]);
      for (final path in [directory.path, archive.path]) {
        LocalPluginSelection select() =>
            localPluginPath(path, directory: path == directory.path);
        final retired = select()..clear();
        await expectLater(
          retired.withPackage((_) async {}, current: () => true),
          throwsFormatException,
        );
        final selection = select();
        final finish = Completer<void>();
        final pending = selection.withPackage(
          (_) => finish.future,
          current: () => true,
        );
        try {
          await expectLater(
            selection.withPackage((_) async {}, current: () => true),
            throwsFormatException,
          );
        } finally {
          finish.complete();
          await pending;
        }
        await expectLater(
          selection.withPackage((_) async {}, current: () => true),
          throwsFormatException,
        );
      }
    },
  );

  group('plugin input ownership', () {
    const client = MethodChannel('app.ekdys/client');
    const block = 64 * 1024;
    late List<int> releases;
    late List<List<Object?>> reads;
    late Future<Uint8List> Function(int count) reply;

    setUp(() {
      releases = [];
      reads = [];
      reply = (count) async =>
          Uint8List(count)..fillRange(0, count, reads.length);
      messenger.setMockMethodCallHandler(client, (call) async {
        if (call.method == 'releasePluginInput') {
          releases.add(call.arguments as int);
          return null;
        }
        expect(call.method, 'readPluginInput');
        final fields = call.arguments as List<Object?>;
        reads.add(fields);
        return reply(fields.last as int);
      });
    });
    tearDown(() => messenger.setMockMethodCallHandler(client, null));

    testWidgets('a stalled release cannot hold its borrower forever', (
      tester,
    ) async {
      final pending = Completer<void>();
      messenger.setMockMethodCallHandler(client, (call) async {
        if (call.method == 'releasePluginInput') {
          releases.add(call.arguments as int);
          await pending.future;
          return null;
        }
        throw MissingPluginException();
      });
      final selection = localPluginFiles('archive', {
        'pluginInput': 7,
        'archiveBytes': 1,
      });
      final read = selection.withPackage((_) async {}, current: () => true);
      Object? failure;
      final observed = read.onError((Object error, StackTrace _) {
        failure = error;
      });
      await tester.pump();
      await tester.pump(selectedFileReadBudget);
      pending.complete();
      await observed;
      expect(failure, isA<TimeoutException>());
      expect(releases, [7]);
      expect(
        tester.takeException(),
        isA<StateError>().having(
          (error) => error.message,
          'code',
          'plugin_input_release_failed',
        ),
      );
    });

    test('a failed input release preserves the original read error', () async {
      final errors = captureCleanupErrors();
      messenger.setMockMethodCallHandler(client, (call) async {
        expect(call.method, 'releasePluginInput');
        releases.add(call.arguments as int);
        throw PlatformException(
          code: 'release_failed',
          message: 'private path',
        );
      });
      final manifest = utf8.encode(
        jsonEncode({
          'resources': [
            {'bytes': 1},
          ],
          'resourcePacks': {'bytes': block},
        }),
      );
      final source = Uint8List.fromList([42]);
      final selection = localPluginFiles('packs', {
        'manifest': manifest,
        'source': source,
        'pluginInput': 8,
      });
      const original = FormatException('package_reference_mismatch');
      final origin = StackTrace.current;
      await expectLater(
        selection
            .withPackage((_) async {
              selection.clear();
              await Future<void>.delayed(Duration.zero);
              expect(source, [42]);
              Error.throwWithStackTrace(original, origin);
            }, current: () => true)
            .onError((Object error, StackTrace stack) {
              expect(stack.toString(), origin.toString());
              Error.throwWithStackTrace(error, stack);
            }),
        throwsA(same(original)),
      );
      selection.clear();
      expect(releases, [8]);
      expect(errors, hasLength(1));
      expect(
        errors.single.exceptionAsString(),
        contains('plugin_input_release_failed'),
      );
      expect(errors.single.stack, isNotNull);
      expect(errors.single.toString(), isNot(contains('private path')));
      expect(manifest.every((byte) => byte == 0), isTrue);
      expect(source, [0]);
    });

    test('unclaimed and unused grants report failures exactly once', () async {
      final errors = captureCleanupErrors();
      messenger.setMockMethodCallHandler(client, (call) async {
        expect(call.method, 'releasePluginInput');
        releases.add(call.arguments as int);
        if (releases.length > 2) return null;
        throw PlatformException(
          code: 'release_failed',
          message: 'private path',
          details: {'pluginInput': call.arguments},
        );
      });
      localPluginFiles('archive', {'pluginInput': 1, 'archiveBytes': 1})
        ..clear()
        ..clear();
      final source = Uint8List.fromList([1, 2]);
      expect(
        () =>
            localPluginFiles('rejected', {'pluginInput': 2, 'source': source}),
        throwsFormatException,
      );
      await Future<void>.delayed(Duration.zero);
      expect(releases, [1, 2]);
      expect(source, [0, 0]);
      expect(errors, hasLength(2));
      for (final error in errors) {
        expect(
          error.exceptionAsString(),
          contains('plugin_input_release_failed'),
        );
        expect(error.toString(), isNot(contains('private path')));
      }
    });

    test('native packs are pulled in order and returned once, including split blocks', () async {
      final manifest = utf8.encode(
        jsonEncode({
          'resources': [
            {'bytes': 2 * block + 3},
          ],
          'resourcePacks': {'bytes': block},
        }),
      );
      final selection = localPluginFiles('packs', {
        'manifest': manifest,
        'source': Uint8List.fromList([42]),
        'pluginInput': 7,
      });
      expect(reads, isEmpty);
      await selection.withPackage((input) async {
        final payload = input.payload!;
        expect(await payload.read(2), [1, 1]);
        final bytes = await payload.read(payload.remaining);
        expect([bytes.first, bytes[block - 2], bytes.last], [2, 3, 4]);
        payload.releaseBlock(bytes);
        expect(bytes.every((byte) => byte == 0), isTrue);
        expect(payload.remaining, 0);
      }, current: () => true);
      selection.clear();
      expect(reads, [
        [7, 0, block, 0, 2],
        [7, 0, block, 2, block - 2],
        [7, 1, block, 0, block],
        [7, 2, 3, 0, 3],
      ]);
      expect(releases, [7]);
      expect(manifest.every((byte) => byte == 0), isTrue);
    });

    test('an unread, malformed or expired grant is released without reading a byte', () async {
      localPluginFiles('unused', {'pluginInput': 1, 'archiveBytes': 50})
        ..clear()
        ..clear();
      expect(
        () => localPluginFiles('empty', {'pluginInput': 2, 'archiveBytes': 0}),
        throwsFormatException,
      );
      final expired = localPluginFiles('expired', {
        'pluginInput': 3,
        'archiveBytes': 50,
      });
      await expectLater(
        expired.withPackage((_) async => fail('expired'), current: () => false),
        throwsFormatException,
      );
      expect(releases, [1, 2, 3]);
      expect(reads, isEmpty);
    });

    test(
      'a revoked grant cannot deliver late bytes or lend the cursor twice',
      () async {
        final pending = Completer<Uint8List>();
        reply = (_) => pending.future;
        final selection = localPluginFiles('archive', {
          'pluginInput': 9,
          'archiveBytes': 4,
        });
        await selection.withPackage((input) async {
          final payload = input.payload!;
          final read = payload.read(4);
          await expectLater(payload.read(4), throwsFormatException);
          selection.clear();
          pending.complete(Uint8List(4));
          await expectLater(read, throwsFormatException);
          expect(payload.remaining, 4);
        }, current: () => true);
        expect(releases, [9]);
        expect(reads, [
          [9, -1, 4, 0, 4],
        ]);
      },
    );

    test(
      'timed out plugin reads only report an unexpected late failure',
      () async {
        final errors = captureCleanupErrors();
        for (final failure in [
          const FormatException('package_unreadable'),
          SelectionFailure.cancelled,
          TimeoutException('package_unreadable'),
          StateError('private path'),
        ]) {
          final pending = Completer<Uint8List>();
          final payload = PluginPayload(4, (_, _) => pending.future);
          await expectLater(
            payload.read(4, timeout: Duration.zero),
            throwsA(isA<TimeoutException>()),
          );
          pending.completeError(failure, StackTrace.current);
          await Future<void>.delayed(Duration.zero);
        }
        expect(errors, hasLength(1));
        expect(
          errors.single.exceptionAsString(),
          contains('plugin_input_cleanup_failed'),
        );
        expect(errors.single.toString(), isNot(contains('private path')));
      },
    );

    test(
      'timeouts and wrong sizes wipe late buffers and retire the reader',
      () async {
        for (final late in [true, false]) {
          final pending = Completer<Uint8List>();
          final payload = PluginPayload(4, (_, _) => pending.future);
          final bytes = Uint8List.fromList([3, 4]);
          final operation = payload.read(4, timeout: Duration.zero);
          if (!late) pending.complete(bytes);
          await expectLater(
            operation,
            late ? throwsA(isA<TimeoutException>()) : throwsFormatException,
          );
          if (late) pending.complete(bytes);
          await expectLater(payload.read(4), throwsFormatException);
          expect(bytes, [0, 0]);
        }
      },
    );
  });

  test('invalid plugin files do not retain the selected buffers', () {
    final source = Uint8List.fromList([9, 8]);
    final extra = Uint8List.fromList([7]);
    expect(
      () => localPluginFiles('fixture', {'source': source, 'extra': extra}),
      throwsFormatException,
    );
    expect(source, [0, 0]);
    expect(extra, [0]);
  });

  test(
    'closing a picker cannot erase an in-flight package or lend it twice',
    () async {
      final manifest = Uint8List.fromList([1]);
      final source = Uint8List.fromList([2, 3]);
      final selection = localPluginFiles('fixture', {
        'manifest': manifest,
        'source': source,
      });
      final finish = Completer<void>();
      final write = selection.withPackage((files) async {
        await finish.future;
        expect(files.buffers, [
          [1],
          [2, 3],
        ]);
        throw const FormatException('rejected');
      }, current: () => true);
      selection.clear();
      await expectLater(
        selection.withPackage((_) async {}, current: () => true),
        throwsFormatException,
      );
      finish.complete();
      await expectLater(write, throwsFormatException);
      expect(manifest, [0]);
      expect(source, [0, 0]);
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
        onDropped: (_) {},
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
