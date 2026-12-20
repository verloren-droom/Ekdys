import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/bridge/bundled_cli_process.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/frames.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('app.ekdys/plugin-runtime');
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  tearDown(() => messenger.setMockMethodCallHandler(channel, null));

  test(
    'bundled CLI discovery selects the executable present beside the app',
    () async {
      final directory = await Directory.systemTemp.createTemp(
        'ekdys-cli-location-',
      );
      addTearDown(() => directory.delete(recursive: true));
      final prefix = '${directory.path}${Platform.pathSeparator}';
      final extensionless = File('${prefix}ekdys-cli');
      final windowsExecutable = File('${prefix}ekdys-cli.exe');

      await windowsExecutable.writeAsString('synthetic executable');
      expect(
        await CliConnection.locateBundledExecutable(directory),
        windowsExecutable.path,
      );

      await windowsExecutable.delete();
      await extensionless.writeAsString('synthetic executable');
      expect(
        await CliConnection.locateBundledExecutable(directory),
        extensionless.path,
      );
    },
  );

  test(
    'native launcher reports a usable path and custody capability',
    () async {
      expect(await BundledCliProcess.launchInfo(), isNull);
      final path = File(Platform.resolvedExecutable).absolute.path;
      for (final (mode, expected) in [
        ('owned', PluginRuntimeCustody.owned),
        ('resumable', PluginRuntimeCustody.resumable),
      ]) {
        messenger.setMockMethodCallHandler(channel, (call) async {
          expect(call.method, 'launchInfo');
          return [path, mode];
        });
        expect(await BundledCliProcess.launchInfo(), (path, expected));
      }
      messenger.setMockMethodCallHandler(
        channel,
        (_) async => ['relative', 'owned'],
      );
      await expectLater(BundledCliProcess.launchInfo(), throwsFormatException);
      messenger.setMockMethodCallHandler(channel, (_) async {
        throw PlatformException(code: 'gui_runtime_unavailable');
      });
      await expectLater(
        BundledCliProcess.launchInfo(),
        throwsA(isA<PlatformException>()),
      );
    },
  );

  test('native custody requires the private plugin directory', () async {
    final executable = File(Platform.resolvedExecutable).absolute.path;
    for (final custody in [
      PluginRuntimeCustody.owned,
      PluginRuntimeCustody.resumable,
    ]) {
      final runtime = CliConnection(custody: custody, executable: executable);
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
      custody: PluginRuntimeCustody.owned,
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
      final hello = {
        'version': 1,
        'session': 'a' * 64,
        'cliVersion': '0.1.1',
        'capabilities': ['widget.echo', 'plugin.library'],
      };
      final frames = <Uint8List>[encodeFrame(hello)];
      List<Object?>? parked;
      var sequence = 0;
      var reads = 0;
      final operations = <String>[];
      final firstLogo = Completer<void>();
      final releaseLogo = Completer<void>();
      var watches = 0;
      var stops = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'attach') {
          expect(call.arguments, '/library');
          return [42, ...?parked];
        }
        final args = call.arguments as List;
        expect(args.first, 42);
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
          case 'watchExit':
            watches++;
            return null;
          case 'park':
            expect(args.last, [sequence, hello]);
            parked = (args.last as List).cast<Object?>();
            return true;
          case 'finishInput':
            stops++;
            await messenger.handlePlatformMessage(
              channel.name,
              const StandardMethodCodec().encodeMethodCall(
                const MethodCall('exited', [42, 0]),
              ),
              (_) {},
            );
            return null;
          default:
            throw StateError(call.method);
        }
      });

      CliConnection connection() {
        final runtime = CliConnection(
          pluginDirectory: '/library',
          custody: PluginRuntimeCustody.resumable,
          executable: File(Platform.resolvedExecutable).absolute.path,
        );
        addTearDown(runtime.dispose);
        return runtime;
      }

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
      expect(watches, 1);
      expect(reads, 5);

      final next = connection();
      await next.connect(next.executable);
      expect(next.processId, 42);
      expect(next.status, RuntimeStatus.ready);
      expect(reads, 5);
      expect((await next.request('plugin_list', {}))['sequence'], 5);
      await next.close();
      expect(stops, 1);
      expect(watches, 2);
      expect(reads, 6);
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
        if (call.method == 'start') return 42;
        final args = call.arguments as List;
        expect(args.first, 42);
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
        custody: PluginRuntimeCustody.owned,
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
