import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/frames.dart';
import 'package:ekdys_client/platform/bundled_cli_process.dart';
import 'package:ekdys_client/platform/cli_launcher.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = runtimeChannel;
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  tearDown(() => messenger.setMockMethodCallHandler(channel, null));

  final executable = File(Platform.resolvedExecutable).absolute.path;
  final hello = {
    'version': 1,
    'session': 'a' * 64,
    'cliVersion': '0.1.1',
    'capabilities': ['widget.echo', 'plugin.library'],
  };
  CliConnection connection([CliLauncher launcher = CliLauncher.resumable]) {
    final runtime = CliConnection(
      pluginDirectory: '/library',
      launcher: launcher,
      executable: executable,
    );
    addTearDown(runtime.dispose);
    return runtime;
  }

  test('only the intended platform launcher can open a session or preview', () {
    for (final (system, normal, preview) in [
      ('linux', CliLauncher.direct, CliLauncher.direct),
      ('macos', CliLauncher.resumable, CliLauncher.direct),
      ('windows', CliLauncher.owned, CliLauncher.owned),
      ('android', CliLauncher.owned, CliLauncher.unavailable),
      ('ios', CliLauncher.unavailable, CliLauncher.unavailable),
      ('other', CliLauncher.unavailable, CliLauncher.unavailable),
    ]) {
      expect(CliLauncher.forSystem(system, preview: false), normal);
      expect(CliLauncher.forSystem(system, preview: true), preview);
    }
  });

  test(
    'sibling lookup accepts only the local executable name and a regular file',
    () async {
      final directory = await Directory.systemTemp.createTemp(
        'ekdys-cli-location-',
      );
      addTearDown(() => directory.delete(recursive: true));
      final prefix = '${directory.path}${Platform.pathSeparator}';
      final local = File(
        '${prefix}ekdys-cli${Platform.isWindows ? '.exe' : ''}',
      );
      final foreign = File(
        '${prefix}ekdys-cli${Platform.isWindows ? '' : '.exe'}',
      );
      expect(await locateSiblingCli(directory), isNull);
      await foreign.writeAsString('other platform');
      expect(await locateSiblingCli(directory), isNull);
      await local.writeAsString('synthetic executable');
      expect(await locateSiblingCli(directory), local.path);
      await local.delete();
      if (!Platform.isWindows) {
        final link = await Link(local.path).create(foreign.path);
        expect(await locateSiblingCli(directory), isNull);
        await link.delete();
      }
      await Directory(local.path).create();
      expect(await locateSiblingCli(directory), isNull);
    },
  );

  test(
    'native discovery requires the expected capability and an absolute path',
    () async {
      expect(await CliLauncher.owned.locate(), isNull);
      for (final launcher in [CliLauncher.owned, CliLauncher.resumable]) {
        messenger.setMockMethodCallHandler(channel, (call) async {
          expect(call.method, 'launchInfo');
          return [executable, launcher.name];
        });
        expect(await launcher.locate(), executable);
        expect(await CliLauncher.unavailable.locate(), isNull);
        final other = launcher == CliLauncher.owned
            ? CliLauncher.resumable
            : CliLauncher.owned;
        expect(await other.locate(), isNull);
      }
      messenger.setMockMethodCallHandler(
        channel,
        (_) async => ['relative', 'owned'],
      );
      expect(await CliLauncher.owned.locate(), isNull);
      messenger.setMockMethodCallHandler(channel, (_) async {
        throw PlatformException(code: 'gui_runtime_unavailable');
      });
      expect(await CliLauncher.owned.locate(), isNull);
    },
  );

  test('native custody requires the private plugin directory', () async {
    for (final launcher in [CliLauncher.owned, CliLauncher.resumable]) {
      final runtime = CliConnection(launcher: launcher, executable: executable);
      addTearDown(runtime.dispose);
      await runtime.connect(executable);
      expect(runtime.status, RuntimeStatus.failed);
      expect(runtime.error, 'gui_runtime_unavailable');
      expect(runtime.processId, isNull);
      await runtime.close();
    }
  });

  test('native custody uses the executable selected by the launcher', () async {
    final executable = File(Platform.resolvedExecutable).absolute;
    final runtime = CliConnection(
      launcher: CliLauncher.owned,
      executable: executable.path,
      pluginDirectory: executable.parent.path,
    );
    addTearDown(runtime.dispose);
    messenger.setMockMethodCallHandler(channel, (_) async {
      fail('A different executable must be rejected before launching.');
    });

    final other = '${executable.parent.path}${Platform.pathSeparator}other-cli';
    await runtime.connect(other);
    expect(runtime.status, RuntimeStatus.failed);
    expect(runtime.error, 'gui_runtime_unavailable');
    expect(runtime.processId, isNull);
  });

  test(
    'macOS reuses the GUI handshake and next sequence after parking',
    () async {
      final frames = <Uint8List>[encodeFrame(hello)];
      List<Object?>? parked;
      var sequence = 0;
      var reads = 0;
      final operations = <String>[];
      final firstLogo = Completer<void>();
      final releaseLogo = Completer<void>();
      final waits = <Completer<int?>>[];
      var lease = 0;
      var stops = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'attach') {
          expect(call.arguments, '/library');
          return [42, ++lease, ...?parked];
        }
        final args = call.arguments as List;
        expect(args.first, lease);
        switch (call.method) {
          case 'read':
            reads++;
            return frames.removeAt(0);
          case 'write':
            final payload = args.last as Uint8List;
            final reader = FrameReader(Stream.value(payload));
            final request = await reader.read();
            await reader.close();
            expect(request['session'], hello['session']);
            expect(request['sequence'], ++sequence);
            operations.add(request['operation'] as String);
            if (request['operation'] == 'plugin_logo' &&
                !firstLogo.isCompleted) {
              firstLogo.complete();
              await releaseLogo.future;
            }
            frames.add(encodeFrame({'sequence': sequence, 'status': 'ready'}));
            return null;
          case 'wait':
            final wait = Completer<int?>();
            waits.add(wait);
            return wait.future;
          case 'park':
            expect(args.last, [sequence, hello]);
            parked = (args.last as List).cast<Object?>();
            waits.last.complete(null);
            return true;
          case 'finishInput':
            stops++;
            waits.last.complete(0);
            return null;
          default:
            throw StateError(call.method);
        }
      });

      final first = connection();
      await first.connect(first.executable);
      final loading = first.readPluginLogo('a' * 64, () => true);
      await firstLogo.future;
      expect(first.busy, isFalse);
      var wanted = true;
      final stale = first.readPluginLogo('b' * 64, () => wanted);
      final queued = first.readPluginLogo('c' * 64, () => true);
      final foreground = first.request('plugin_list', {});
      expect(first.busy, isTrue);
      wanted = false;
      releaseLogo.complete();
      expect((await loading)?['sequence'], 1);
      expect((await foreground)['sequence'], 2);
      expect(await stale, isNull);
      expect((await queued)?['sequence'], 3);
      expect(operations, ['plugin_logo', 'plugin_list', 'plugin_logo']);
      final last = first.readPluginLogo('d' * 64, () => true);
      final parking = first.parkForTray();
      expect((await last)?['sequence'], 4);
      expect(await parking, isTrue);
      await first.close();
      expect(stops, 0);
      expect(waits, hasLength(1));
      expect(reads, 5);

      final next = connection();
      await next.connect(next.executable);
      expect(next.processId, 42);
      expect(next.status, RuntimeStatus.ready);
      expect(reads, 5);
      expect((await next.request('plugin_list', {}))['sequence'], 5);
      await next.close();
      expect(stops, 1);
      expect(waits, hasLength(2));
      expect(reads, 6);
    },
  );

  test(
    'a native process requires both a positive pid and a connection token',
    () async {
      for (final result in <Object>[
        42,
        [42],
        [0, 1],
        [42, 0],
        [42, '1'],
        [42, 1, 2, hello],
      ]) {
        messenger.setMockMethodCallHandler(channel, (_) async => result);
        await expectLater(BundledCliProcess.start('library'), throwsStateError);
      }
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'startPreview') return [42, 5];
        expect(call.method, 'wait');
        expect(call.arguments, [5, null]);
        return null;
      });
      final preview = await BundledCliProcess.start(null);
      await expectLater(preview.completion, throwsStateError);
    },
  );

  test(
    'a connection keeps its own token after another attachment to the same pid',
    () async {
      var lease = 0;
      final oldExit = Completer<int?>();
      final newExit = Completer<int?>();
      final closed = <int>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'attach') return [42, ++lease, 1, hello];
        final owner = (call.arguments as List).first as int;
        if (call.method == 'wait') {
          return owner == 1 ? oldExit.future : newExit.future;
        }
        expect(call.method, 'finishInput');
        if (owner != lease) {
          throw PlatformException(code: 'gui_runtime_unavailable');
        }
        closed.add(owner);
        newExit.complete(0);
        return null;
      });
      final first = await BundledCliProcess.attach('/library');
      final waiting = first.completion;
      final next = connection();
      await next.connect(executable);
      oldExit.complete(null);
      expect(await waiting, isNull);
      await expectLater(first.stdin.close(), throwsA(isA<PlatformException>()));
      expect(next.status, RuntimeStatus.ready);
      expect(closed, isEmpty);
      await next.close();
      expect(closed, [2]);
    },
  );

  test(
    'closing during handoff drains the original connection through actual exit',
    () async {
      final runtime = connection();
      final parking = Completer<void>();
      final parked = Completer<bool>();
      final wait = Completer<int?>();
      final stopped = Completer<int>();
      final waitingForExit = Completer<void>();
      final calls = <String>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'attach') return [42, 9, 1, hello];
        expect((call.arguments as List).first, 9);
        calls.add(call.method);
        switch (call.method) {
          case 'wait':
            if (!wait.isCompleted) return wait.future;
            waitingForExit.complete();
            return stopped.future;
          case 'park':
            parking.complete();
            return parked.future;
          case 'finishInput':
            wait.complete(null);
            return null;
          default:
            fail(call.method);
        }
      });
      await runtime.connect(executable);
      final pending = runtime.parkForTray();
      await parking.future;
      var closed = false;
      final closing = runtime.close().then((_) => closed = true);
      await waitingForExit.future;
      parked.complete(true);
      expect(await pending, isFalse);
      expect(closed, isFalse);
      stopped.complete(0);
      await closing;
      expect(calls, ['wait', 'park', 'finishInput', 'wait']);
      expect(runtime.status, RuntimeStatus.disconnected);
      expect(runtime.error, isNull);
    },
  );

  test(
    'late launches are collected without accepting a handshake after close',
    () async {
      final runtime = connection(CliLauncher.owned);
      final started = Completer<void>();
      final launch = Completer<List<int>>();
      final calls = <String>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'start') {
          started.complete();
          return launch.future;
        }
        expect((call.arguments as List).first, 14);
        calls.add(call.method);
        return call.method == 'wait' ? 0 : null;
      });
      final opening = runtime.connect(executable);
      await started.future;
      final closing = runtime.close();
      launch.complete([42, 14]);
      await (opening, closing).wait;
      expect(calls, ['finishInput', 'wait', 'read']);
      expect(runtime.status, RuntimeStatus.disconnected);
      expect(runtime.processId, isNull);
    },
  );

  test(
    'a stalled launch cannot block close or revoke a later attachment',
    () async {
      final runtime = connection();
      final starting = Completer<void>();
      final delayed = Completer<List<int>>();
      final collected = Completer<void>();
      final exit = Completer<int>();
      var launches = 0;
      final finished = <int>[];
      final waits = <int>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'attach') {
          if (++launches == 1) {
            starting.complete();
            return delayed.future;
          }
          return [42, 2, 0, hello];
        }
        final lease = (call.arguments as List).first as int;
        switch (call.method) {
          case 'finishInput':
            finished.add(lease);
            if (lease == 2) exit.complete(0);
            return null;
          case 'wait':
            waits.add(lease);
            if (lease == 2) return exit.future;
            return 0;
          case 'read':
            expect(lease, 1);
            collected.complete();
            return null;
          default:
            fail(call.method);
        }
      });

      final opening = runtime.connect(executable);
      await starting.future;
      final closing = runtime.close();
      await (opening, closing).wait.timeout(const Duration(seconds: 6));
      expect(runtime.status, RuntimeStatus.disconnected);
      await runtime.connect(executable);
      expect(runtime.status, RuntimeStatus.ready);
      delayed.complete([42, 1]);
      await collected.future;
      expect(finished, [1]);
      expect(waits, [2, 1]);
      expect(runtime.processId, 42);
      expect(runtime.status, RuntimeStatus.ready);
      await runtime.close();
      expect(runtime.error, isNull);
      expect(finished, [1, 2]);
    },
  );

  test(
    'an invalid resumed handshake closes and collects the same attachment',
    () async {
      final calls = <String>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'attach') return [42, 7, -1, hello];
        expect((call.arguments as List).first, 7);
        calls.add(call.method);
        return call.method == 'wait' ? 1 : null;
      });
      final runtime = connection();
      await runtime.connect(executable);
      expect(runtime.status, RuntimeStatus.failed);
      expect(runtime.error, 'gui_connection_failed');
      expect(runtime.processId, isNull);
      expect(calls, ['finishInput', 'wait']);
    },
  );

  test(
    'bundled CLI writes a full archive in order with one native write pending',
    () async {
      final source = Uint8List(maxPluginArchiveBytes + 7);
      for (var i = 0; i < source.length; i++) {
        source[i] = i % 251;
      }
      final archive = Uint8List.sublistView(source, 7);
      final firstWrite = Completer<void>();
      final resume = Completer<void>();
      var written = 0;
      var calls = 0;
      var closed = false;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'start') return [42, 19];
        final args = call.arguments as List;
        expect(args.first, 19);
        if (call.method == 'finishInput') {
          closed = true;
          return null;
        }
        expect(call.method, 'write');
        final bytes = args.last as Uint8List;
        expect(bytes.length, inInclusiveRange(1, 256 * 1024));
        if (++calls == 1) {
          firstWrite.complete();
          await resume.future;
        }
        final end = written + bytes.length;
        expect(
          listEquals(bytes, Uint8List.sublistView(archive, written, end)),
          isTrue,
        );
        written = end;
        return null;
      });
      final child = await BundledCliProcess.start('library');
      child.stdin.add(archive);
      final flushed = child.stdin.flush();
      await firstWrite.future;
      expect(calls, 1);
      expect(written, 0);
      resume.complete();
      await flushed;
      await child.stdin.close();
      expect(written, archive.length);
      expect(closed, isTrue);
    },
  );

  test(
    'closing from the connecting notification prevents an unowned launch',
    () async {
      var starts = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        starts++;
        throw StateError('unexpected native call');
      });
      final connection = CliConnection(
        pluginDirectory: '/library',
        launcher: CliLauncher.owned,
      );
      connection.addListener(() {
        if (connection.status == RuntimeStatus.connecting) {
          unawaited(connection.close());
        }
      });
      addTearDown(connection.dispose);
      await connection.connect(File(Platform.resolvedExecutable).absolute.path);
      expect(starts, 0);
      expect(connection.processId, isNull);
      expect(connection.status, RuntimeStatus.disconnected);
    },
  );
}
