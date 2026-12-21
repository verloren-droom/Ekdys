import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/device_access.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart' show AppLifecycleState;
import 'package:flutter_test/flutter_test.dart';

const cli = String.fromEnvironment('EKDYS_TEST_CLI');
const channel = MethodChannel('app.ekdys/device');

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  final skip = cli.isEmpty ? 'Requires the CLI and worker binaries.' : false;

  // Use separate permissions for each fixture to preserve the real package budget.
  for (final operation in nativeDeviceOperations) {
    test('real CLI and worker deliver one scoped $operation result', () async {
      final bridge = ClientBridge();
      addTearDown(() async {
        messenger.setMockMethodCallHandler(channel, null);
        await bridge.close();
        bridge.dispose();
      });
      bridge.notificationLabels = () => [
        'System notifications',
        'Open the app',
      ];
      var calls = 0;
      var systemRequests = 0;
      var allow = true;
      var systemAllows = true;
      var deviceStatus = 'ok';
      Completer<void>? waiting;
      Completer<void>? release;
      bridge.confirmDevice = (plugin, capability, text, remaining) async {
        expect(plugin, 'dev.test.device');
        expect(capability, operation);
        if (operation == 'client.clipboard.write') expect(text, isNotNull);
        return allow;
      };
      final expected = switch (operation) {
        'client.camera.capture' => {
          'jpeg': '/9j/4AAQSkZJRgABAgAAAQABAAD//gAPTGF2YzYzLjEuMTAyAP/bAEMACAQEBAQEBQUFBQUFBgYGBgYGBgYGBgYGBgcHBwgICAcHBwYGBwcICAgICQkJCAgICAkJCgoKDAwLCw4ODhERFP/EAEoAAQAAAAAAAAAAAAAAAAAAAAABAQAAAAAAAAAAAAAAAAAAAAAQAQAAAAAAAAAAAAAAAAAAAAARAQAAAAAAAAAAAAAAAAAAAAD/wAARCAAIAAgDASIAAhEAAxEA/9oADAMBAAIRAxEAPwAAD//Z',
        },
        'client.microphone.record' => {'pcm': base64.encode(Uint8List(8000))},
        'client.location.approximate' => {
          'latitudeTenths': 42,
          'longitudeTenths': -37,
        },
        'client.bluetooth.scan' => {'nearby': false},
        'client.nfc.read' || 'client.clipboard.read' => {'text': 'Synthetic'},
        _ => <String, Object>{},
      };
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'available') return true;
        if (call.method == 'cancel') return null;
        if (call.method == 'authorize') {
          systemRequests++;
          expect(call.arguments['notification'], isNull);
          waiting?.complete();
          if (release != null) await release.future;
          return {'status': systemAllows ? 'authorized' : 'denied'};
        }
        expect(call.method, 'perform');
        expect(call.arguments['capability'], operation);
        if (operation == notificationOperation) {
          expect(call.arguments['notification'], [
            'System notifications',
            'Open the app',
          ]);
        }
        if (operation == 'client.clipboard.write') {
          expect(call.arguments['text'], 'Synthetic');
        }
        calls++;
        return {'status': deviceStatus, if (deviceStatus == 'ok') ...expected};
      });
      final manifest = {
        'formatVersion': 1,
        'apiVersion': 1,
        'name': 'dev.test.device',
        'version': '0.1.1',
        'target': 'client',
        'main': 'plugin.js',
        'contributions': [
          {'type': 'ui.navigation', 'label': 'Devices'},
        ],
        'permissions': [
          {
            'capability': operation,
            'scope': 'self',
            'required': false,
            'purpose': 'Synthetic test',
          },
        ],
      };
      final source =
          '''
globalThis.handle = ({event, granted}) => {
  if (granted.length > 1 || granted.some(id => id !== "$operation") ||
      (event && !granted.includes("$operation"))) throw new Error("unexpected grant");
  const result = event?.deviceResult;
  const valid = result && Object.entries(${jsonEncode(expected)}).every(([key, value]) => result[key] === value);
  return {capability:"host.echo",payload:{widgetVersion:1,state:null,
    view:{text:event ? result.status === "ok" && valid ? "delivered" : result.status : "Synthetic",
          actions:[{id:"sample",label:"Sample",device:"$operation"}]}}};
};
''';
      Future<void> open(List<String> grants) async {
        await bridge.openSelected(
          Uint8List.fromList(utf8.encode(jsonEncode(manifest))),
          Uint8List.fromList(utf8.encode(source)),
        );
        expect(bridge.pendingConsent, isNotNull, reason: bridge.error);
        expect(await bridge.consent(bridge.pendingConsent!, grants), isTrue);
      }

      await bridge.start(cli);
      await open([]);
      await bridge.dispatch(bridge.view!.actions.single);
      expect(bridge.error, 'device_permission_denied');
      expect(systemRequests, 0);
      expect(calls, 0);
      await bridge.stop();
      await open([operation]);
      await bridge.dispatch(bridge.view!.actions.single);
      expect(bridge.view?.text, 'delivered', reason: bridge.error);
      expect(systemRequests, 1);
      expect(calls, 1);
      systemAllows = false;
      await bridge.dispatch(bridge.view!.actions.single);
      expect(bridge.view?.text, 'denied');
      expect(systemRequests, 2);
      expect(calls, 1);
      allow = false;
      await bridge.dispatch(bridge.view!.actions.single);
      expect(bridge.view?.text, 'cancelled');
      expect(systemRequests, 2);
      expect(calls, 1);
      if (operation == notificationOperation) {
        allow = true;
        systemAllows = true;
        deviceStatus = 'unknown';
        await bridge.dispatch(bridge.view!.actions.single);
        expect(bridge.view?.text, 'unknown');
        expect(bridge.error, 'device_notification_unknown');
        expect(calls, 2);
        deviceStatus = 'ok';
        await bridge.dispatch(bridge.view!.actions.single);
        expect(bridge.view?.text, 'delivered');
        expect(calls, 3);
      }
      if (operation == 'client.camera.capture') {
        allow = true;
        systemAllows = true;
        waiting = Completer<void>();
        release = Completer<void>();
        final pending = bridge.dispatch(bridge.view!.actions.single);
        await waiting.future;
        bridge.cancelDevice();
        release.complete();
        await pending;
        expect(bridge.view!.text, 'cancelled');
        expect(calls, 1);
      }
    }, skip: skip);
  }

  const picker = MethodChannel('app.ekdys/client');
  test(
    'the current grant exposes one selected text file to its worker',
    () async {
      final bridge = ClientBridge();
      addTearDown(() async {
        messenger.setMockMethodCallHandler(picker, null);
        await bridge.close();
        bridge.dispose();
      });
      final manifest = {
        'formatVersion': 1,
        'apiVersion': 1,
        'name': 'dev.test.import',
        'version': '0.1.1',
        'target': 'client',
        'main': 'plugin.js',
        'contributions': [
          {'type': 'ui.navigation', 'label': 'Text'},
        ],
        'permissions': [
          {
            'capability': readTextFileOperation,
            'scope': 'self',
            'required': false,
            'purpose': 'Import text',
          },
        ],
      };
      const source =
          '''
globalThis.handle = ({event, granted}) => {
  const allowed = granted.includes("$readTextFileOperation");
  const result = event?.deviceResult;
  return {capability:"host.echo",payload:{widgetVersion:1,state:null,view:{
    text:result ? JSON.stringify(result) : allowed ? "ready" : "disabled",
    actions:allowed ? [{id:"import", label:"Import", device:"$readTextFileOperation"}] : []
  }}};
};
''';
      Future<void> open(List<String> grants) async {
        await bridge.openSelected(
          utf8.encode(jsonEncode(manifest)),
          utf8.encode(source),
        );
        expect(bridge.pendingConsent, isNotNull, reason: bridge.error);
        expect(await bridge.consent(bridge.pendingConsent!, grants), isTrue);
      }

      var allow = false;
      var picks = 0;
      bridge.confirmDevice = (_, capability, text, remaining) async {
        expect(capability, readTextFileOperation);
        expect(text, isNull);
        return allow;
      };
      final choices = <Object?>[
        [
          {'name': 'sample.csv', 'bytes': utf8.encode('甲,乙\r\n1,2')},
        ],
        null,
        [
          {'name': 'sample.txt', 'bytes': Uint8List(1025)},
        ],
        [
          {
            'name': 'sample.txt',
            'bytes': Uint8List.fromList([255]),
          },
        ],
        [
          {'name': 'sample.pdf', 'bytes': utf8.encode('unexpected')},
        ],
        [
          {'name': 'sample.json', 'bytes': utf8.encode('{')},
        ],
      ];
      messenger.setMockMethodCallHandler(picker, (call) async {
        expect(call.method, 'selectAttachmentFiles');
        expect(call.arguments['maxCount'], 1);
        expect(call.arguments['types'], contains('text/plain'));
        return choices[picks++];
      });
      await bridge.start(cli);
      await open([]);
      expect(bridge.view!.text, 'disabled');
      expect(bridge.view!.actions, isEmpty);
      await bridge.stop();
      await open([readTextFileOperation]);
      expect(bridge.view!.text, 'ready');
      Future<void> check(Map<String, String> expected) async {
        await bridge.dispatch(bridge.view!.actions.single);
        expect(jsonDecode(bridge.view!.text), expected, reason: bridge.error);
      }

      await check({'status': 'cancelled'});
      expect(picks, 0);
      allow = true;
      await check({'status': 'ok', 'text': '甲,乙\r\n1,2'});
      await check({'status': 'cancelled'});
      for (var i = 2; i < choices.length; i++) {
        await check({'status': 'failed'});
      }
      expect(picks, choices.length);
    },
    skip: skip,
  );

  testWidgets(
    'the picker drops cancelled and expired results and waits for resume',
    (tester) async {
      final access = DeviceAccess();
      final binding = tester.binding;
      final choice = [
        {'name': 'ok.txt', 'bytes': utf8.encode('selected')},
      ];
      var reply = Completer<Object?>();
      messenger.setMockMethodCallHandler(picker, (_) async => reply.future);
      addTearDown(() => messenger.setMockMethodCallHandler(picker, null));
      final cancelled = access.perform('a', readTextFileOperation, 1000);
      await tester.pump();
      expect(await access.cancel('a'), isTrue);
      expect(await cancelled, {'status': 'cancelled'});
      reply.complete(choice);
      await tester.pump();
      reply = Completer<Object?>();
      final expired = access.perform('b', readTextFileOperation, 1000);
      await tester.pump(const Duration(seconds: 1));
      expect(await expired, {'status': 'timeout'});
      expect(access.selectingFile, isNull);
      reply.complete(choice);
      await tester.pump();
      reply = Completer<Object?>();
      final pending = access.perform('c', readTextFileOperation, 1000);
      await tester.pump();
      binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
      reply.complete(choice);
      await tester.pump();
      expect(access.selectingFile, isNotNull);
      final released = access.selectingFile!.then(
        (_) => access.selectingFile == null,
      );
      expect(await access.perform('d', readTextFileOperation, 1000), {
        'status': 'unavailable',
      });
      binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump();
      expect(await pending, {'status': 'ok', 'text': 'selected'});
      expect(await released, isTrue);
      expect(access.selectingFile, isNull);
    },
  );

  test('missing platform adapter reports unavailable', () async {
    expect(await DeviceAccess().perform('sample', 'client.nfc.read', 1000), {
      'status': 'unavailable',
    });
  });
}
