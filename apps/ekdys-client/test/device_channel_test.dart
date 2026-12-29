import 'dart:async';

import 'package:ekdys_client/bridge/device_access.dart';
import 'package:ekdys_client/bridge/device_request.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart' show AppLifecycleState;
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('app.ekdys/device');
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const read = 'client.clipboard.read';
  const write = 'client.clipboard.write';
  tearDown(() => messenger.setMockMethodCallHandler(channel, null));

  test('device replies carry only the action identity and current grant', () {
    final request = '1' * 32;
    final action = {
      'widgetId': 7,
      'revision': 2,
      'action': 'copy',
      'value': 'input',
      'quote': 'quote',
    };
    final fields = {
      'sequence': 1,
      'request': request,
      'widgetId': 7,
      'revision': 2,
    };
    final start = {
      ...fields,
      'status': 'device_request',
      'capability': write,
      'text': 'copy',
      'timeoutMs': 500,
    };
    final pending = DeviceRequest.read(
      action,
      start,
      write,
      'copy',
      Stopwatch(),
    );
    expect(pending.reply({'status': 'authorized'}), {
      'widgetId': 7,
      'revision': 2,
      'action': 'copy',
      'device': {
        'request': request,
        'result': {'status': 'authorized'},
      },
    });
    final ready = {...fields, 'status': 'device_ready', 'timeoutMs': 150};
    const exchange = Duration(milliseconds: 100);
    expect(
      pending.executionTime(ready, exchange),
      const Duration(milliseconds: 50),
    );
    for (final change in [
      {'request': '2' * 32},
      {'widgetId': 8},
      {'revision': 3},
      {'extra': true},
      {'timeoutMs': 501},
      {'timeoutMs': -1},
    ]) {
      expect(
        () => pending.executionTime({...ready, ...change}, exchange),
        throwsFormatException,
      );
    }
  });

  test(
    'two workspaces isolate cancellation and drain one acknowledgement',
    () async {
      final left = DeviceAccess();
      final right = DeviceAccess();
      final cancels = <String>[];
      final released = Completer<void>();
      final replies = {
        'left': Completer<Object>(),
        'right': Completer<Object>(),
      };
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'cancel') {
          cancels.add(call.arguments as String);
          await released.future;
          return null;
        }
        return replies[call.arguments['request']]!.future;
      });
      final old = left.perform('left', write, 1000);
      final kept = right.perform('right', read, 1000);
      final cleanup = left.cancel();
      expect(left.cancel(), same(cleanup));
      expect(await left.perform('replacement', read, 1000), {
        'status': 'unavailable',
      });
      replies['right']!.complete({'status': 'ok', 'text': 'accepted'});
      expect(await kept, {'status': 'ok', 'text': 'accepted'});
      expect(right.cancel(), isNull);
      released.complete();
      expect(await cleanup, isTrue);
      expect(await old, {'status': 'unknown'});
      expect(cancels, ['left']);
      replies['left']!.complete({'status': 'ok'});
      expect(left.cancel(), isNull);
      expect(await left.perform('right', read, 1000), {
        'status': 'ok',
        'text': 'accepted',
      });
    },
  );

  testWidgets('native timeout cancels once and ignores late data', (
    tester,
  ) async {
    for (final (capability, status) in [
      (read, 'timeout'),
      (write, 'unknown'),
    ]) {
      final access = DeviceAccess();
      final reply = Completer<Object>();
      final calls = <(String, Object?)>[];
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add((
          call.method,
          call.method == 'cancel' ? call.arguments : call.arguments['request'],
        ));
        if (call.method != 'cancel') return reply.future;
        return null;
      });
      final result = access.perform('active', capability, 1000);
      await tester.pump(const Duration(seconds: 1));
      expect(await result, {'status': status});
      expect(access.cancel(), isNull);
      reply.complete({'status': 'ok', 'text': 'late'});
      await tester.pump();
      expect(calls, [
        ('perform', 'active'),
        ('cancel', 'active'),
      ], reason: capability);
    }
  });

  testWidgets('a second hide before file delivery cannot publish content', (
    tester,
  ) async {
    const picker = MethodChannel('app.ekdys/client');
    final access = DeviceAccess();
    final binding = tester.binding;
    final reply = Completer<Object>();
    messenger.setMockMethodCallHandler(picker, (_) async => reply.future);
    addTearDown(() => messenger.setMockMethodCallHandler(picker, null));
    final result = access.perform('file', readTextFileOperation, 1000);
    await tester.pump();
    binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    reply.complete([
      {
        'name': 'note.txt',
        'bytes': Uint8List.fromList([65]),
      },
    ]);
    await tester.pump();
    binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await tester.pump();
    binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    expect(await result, {'status': 'cancelled'});
    expect(access.selectingFile, isNull);
  });

  test(
    'file requests distinguish absent pickers, rejection and cancellation',
    () async {
      const picker = MethodChannel('app.ekdys/client');
      const fallback = MethodChannel('plugins.flutter.io/file_selector');
      final access = DeviceAccess();
      Future<Map<String, dynamic>> readFile() =>
          access.perform('file', readTextFileOperation, 1000);
      expect(await readFile(), {'status': 'unavailable'});

      var fallbackCalls = 0;
      messenger.setMockMethodCallHandler(fallback, (_) async {
        fallbackCalls++;
        return <String>[];
      });
      messenger.setMockMethodCallHandler(picker, (_) async {
        throw PlatformException(code: 'denied', message: 'private path');
      });
      addTearDown(() {
        messenger.setMockMethodCallHandler(picker, null);
        messenger.setMockMethodCallHandler(fallback, null);
      });
      expect(await readFile(), {'status': 'failed'});
      messenger.setMockMethodCallHandler(picker, (_) async {
        throw PlatformException(code: 'document_picker_unavailable');
      });
      expect(await readFile(), {'status': 'unavailable'});
      messenger.setMockMethodCallHandler(picker, (_) async {
        throw PlatformException(code: 'document_picker_cancelled');
      });
      expect(await readFile(), {'status': 'cancelled'});
      messenger.setMockMethodCallHandler(picker, (_) async => null);
      expect(await readFile(), {'status': 'cancelled'});
      expect(fallbackCalls, 0);
      expect(access.selectingFile, isNull);
    },
  );

  test('a malformed picker result still releases its native sources', () async {
    const picker = MethodChannel('app.ekdys/client');
    final access = DeviceAccess();
    final released = <int>[];
    messenger.setMockMethodCallHandler(picker, (call) async {
      if (call.method == 'releaseAttachmentSources') {
        released.addAll((call.arguments as List).cast<int>());
        return null;
      }
      expect(call.method, 'selectAttachmentFiles');
      return [
        {'source': 3, 'name': 'item.txt', 'size': 'wrong type'},
      ];
    });
    addTearDown(() => messenger.setMockMethodCallHandler(picker, null));
    expect(await access.perform('file', readTextFileOperation, 1000), {
      'status': 'failed',
    });
    expect(released, [3]);
    expect(access.selectingFile, isNull);
  });

  test('unrecognized capability responses fail closed', () async {
    final access = DeviceAccess();
    for (final reply in [1, 'yes', <Object>[], null]) {
      messenger.setMockMethodCallHandler(channel, (_) async => reply);
      expect(await access.available(read), isFalse);
    }
  });

  test('only notifications can use the passive device path', () async {
    final access = DeviceAccess();
    var invocations = 0;
    messenger.setMockMethodCallHandler(channel, (_) async {
      invocations++;
      return {'status': 'authorized'};
    });
    for (final capability in deviceOperations.difference({
      notificationOperation,
    })) {
      for (final authorize in [true, false]) {
        expect(
          await access.perform(
            'passive',
            capability,
            1000,
            passive: true,
            authorize: authorize,
          ),
          {'status': 'unavailable'},
          reason: capability,
        );
      }
    }
    expect(invocations, 0);
  });

  test('an expired operation never reaches the operating system', () async {
    var invocations = 0;
    messenger.setMockMethodCallHandler(channel, (_) async {
      invocations++;
      return {'status': 'ok'};
    });
    final access = DeviceAccess();
    for (final capability in [
      write,
      read,
      notificationOperation,
      readTextFileOperation,
    ]) {
      expect(await access.perform('expired', capability, 0), {
        'status': 'timeout',
      });
    }
    expect(invocations, 0);
  });

  test(
    'missing or malformed receipts cannot claim that a write failed',
    () async {
      final access = DeviceAccess();
      for (final reply in [
        null,
        true,
        'ok',
        <Object>[],
        {1: 'failed'},
        {'status': 2},
        {'status': 'ok', 'text': 'unexpected'},
        {'status': 'authorized'},
        {'status': 'failed', 'detail': 'unexpected'},
      ]) {
        messenger.setMockMethodCallHandler(channel, (_) async => reply);
        for (final capability in [write, notificationOperation]) {
          expect(await access.perform('write', capability, 1000), {
            'status': 'unknown',
          });
        }
      }
    },
  );

  test('authorization and reads reject malformed system data', () async {
    final access = DeviceAccess();
    for (final reply in [
      null,
      true,
      'ok',
      {1: 2},
      {'status': 'ok'},
      {'status': 'ok', 'text': 1},
      {'status': 'unknown'},
      {'status': 'ok', 'text': 'value', 'extra': 'ignored'},
    ]) {
      messenger.setMockMethodCallHandler(channel, (_) async => reply);
      expect(await access.perform('read', read, 1000), {'status': 'failed'});
      expect(await access.perform('auth', write, 1000, authorize: true), {
        'status': 'failed',
      });
    }
    messenger.setMockMethodCallHandler(
      channel,
      (_) async => {'status': 'failed'},
    );
    expect(await access.perform('write', write, 1000), {'status': 'failed'});
  });
}
