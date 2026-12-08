import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/device_access.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

const cli = String.fromEnvironment('EKDYS_TEST_CLI');
const channel = MethodChannel('app.ekdys/device');

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  final skip = cli.isEmpty ? 'Requires the CLI and worker binaries.' : false;

  // Use separate permissions for each fixture to preserve the real package budget.
  for (final operation in deviceOperations) {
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
        'id': 'dev.test.device',
        'publisher': 'dev.test',
        'version': '0.1.1',
        'target': 'client',
        'entry': 'plugin.js',
        'permissions': [
          for (final id in ['host.echo', operation])
            {
              'capability': id,
              'scope': 'self',
              'required': id == 'host.echo',
              'purpose': 'Synthetic test',
            },
        ],
      };
      final source =
          '''
globalThis.handle = ({event}) => {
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
        expect(await bridge.consent(bridge.pendingConsent!, grants), isTrue);
      }

      await bridge.start(cli);
      await open(['host.echo']);
      await bridge.dispatch(bridge.view!.actions.single);
      expect(bridge.error, 'device_permission_denied');
      expect(systemRequests, 0);
      expect(calls, 0);
      await bridge.stop();
      await open(['host.echo', operation]);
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

  test('missing platform adapter reports unavailable', () async {
    expect(await DeviceAccess().perform('sample', 'client.nfc.read', 1000), {
      'status': 'unavailable',
    });
  });
}
