import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/server_connection.dart';

const _permission = 'client.account.invoke';
const _failure = 'package_reference_mismatch';

final _plugin = InstalledPlugin(
  'dev.test.chat',
  '0.1.1',
  'a' * 64,
  true,
  serverConnection: true,
);

class _LocalRuntime extends TestServerRuntime {
  final closed = <int>[];
  final review = Completer<void>();
  int reviews = 0;
  bool acceptReview = false;

  @override
  Future<Map<String, dynamic>> closeWidget(int widgetId) async {
    if (busy) await review.future;
    closed.add(widgetId);
    return {'sequence': 3, 'status': 'ready'};
  }

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    expect(operation, 'plugin_enable');
    if (fields['review'] == true) {
      reviews++;
      busy = true;
      notifyListeners();
      try {
        await review.future;
        if (!acceptReview) throw const CliOperationError(_failure);
        return {'sequence': 2, 'widgetId': 2, 'status': 'consent'};
      } finally {
        busy = false;
        notifyListeners();
      }
    }
    return {
      'sequence': 1,
      'widgetId': 1,
      'status': 'view',
      'plugin': _plugin.name,
      'revision': 1,
      'view': {'text': 'Local', 'actions': []},
      'lifetimeSeconds': 1800,
    };
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const channel = MethodChannel('app.ekdys/account');

  test(
    'stopping at CLI dispatch drains the replacement before closing',
    () async {
      final runtime = _LocalRuntime()
        ..capabilities = {'widget.echo'}
        ..acceptReview = true;
      final owner = ClientBridge(connection: runtime);
      addTearDown(owner.dispose);
      await owner.enable(_plugin);
      Future<void>? stopping;
      owner.addListener(() {
        if (owner.status == BridgeStatus.connecting && runtime.busy) {
          stopping = owner.stop();
        }
      });
      final review = owner.enable(_plugin, review: true);
      runtime.review.complete();
      await review;
      await stopping;
      expect(runtime.closed, [2]);
      expect(owner.status, BridgeStatus.disconnected);
    },
  );

  for (final stop in ['before request', 'during review', 'never']) {
    test('a rejected local review releases its widget (stop $stop)', () async {
      final runtime = _LocalRuntime()..capabilities = {'widget.echo'};
      final owner = ClientBridge(connection: runtime);
      addTearDown(owner.dispose);
      await owner.enable(_plugin);
      expect(owner.isActive(_plugin), isTrue);
      Future<void>? stopping;
      if (stop == 'before request') {
        owner.addListener(() {
          if (owner.status == BridgeStatus.connecting) stopping = owner.stop();
        });
      }
      final review = owner.enable(_plugin, review: true);
      if (stop != 'before request') expect(runtime.closed, isEmpty);
      if (stop == 'during review') stopping = owner.stop();
      runtime.review.complete();
      await review;
      await stopping;
      expect(owner.error, stop == 'never' ? _failure : isNull);
      expect(runtime.reviews, stop == 'before request' ? 0 : 1);
      expect(runtime.closed, [1]);
      expect(runtime.status, RuntimeStatus.ready);
    });
  }

  for (final (rejected, duringReview) in [
    (true, 'wait'),
    (true, 'stop'),
    (false, 'stop'),
    (false, 'wait'),
    (true, 'replace session'),
  ]) {
    test('account review (rejected $rejected, $duringReview)', () async {
      final runtime = TestServerRuntime(pluginDirectory: '/fixture/plugins')
        ..passwordOnly = true
        ..capabilities = {'widget.echo'};
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      final owner = ClientBridge(connection: runtime)..account = account;
      account.addListener(owner.accountChanged);
      addTearDown(() {
        account.removeListener(owner.accountChanged);
        account.dispose();
        owner.dispose();
        messenger.setMockMethodCallHandler(channel, null);
      });
      final reviewing = Completer<void>();
      final reply = Completer<void>();
      final closed = <int>[];
      var sequence = 0;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'signIn') {
          return {
            'id': 'user:${'a' * 32}',
            'traffic': {'uploaded': 1, 'downloaded': 1, 'elapsedMicros': 1},
          };
        }
        if (call.method == 'cancel') return null;
        final request = call.arguments['request'] as Map;
        if (request['operation'] == 'presence') return null;
        final id = ++sequence;
        final base = {'sequence': id, 'widgetId': request['widgetId'] ?? id};
        switch (request['operation']) {
          case 'open':
            final review = request['review'] == true;
            if (review) {
              reviewing.complete();
              await reply.future;
              if (rejected) {
                return jsonEncode({
                  'sequence': id,
                  'status': 'rejected',
                  'code': _failure,
                });
              }
            }
            return jsonEncode({
              ...base,
              'status': 'consent',
              'plugin': _plugin.name,
              'permissions': [
                {
                  'capability': _permission,
                  'scope': 'self',
                  'purpose': 'Chat',
                  'required': false,
                },
              ],
              'confirmationSeconds': 60,
              'lifetimeSeconds': 1800,
              if (review) 'granted': [_permission],
            });
          case 'consent':
            return jsonEncode({
              ...base,
              'status': 'view',
              'revision': 1,
              'view': {'text': 'Chat', 'actions': []},
            });
          case 'separate':
            return jsonEncode({...base, 'status': 'separated'});
          case 'close':
            closed.add(request['widgetId'] as int);
            return jsonEncode({...base, 'status': 'closed'});
          default:
            fail('Unexpected workspace request');
        }
      });
      await account.saveServer(runtime.origin, utf8.encode('{}'));
      expect(await account.signIn({}), isTrue);
      final session = account.session;
      await owner.enable(_plugin);
      expect(await owner.consent(1, [_permission]), isTrue);
      expect(await owner.separate(), isTrue);
      final review = owner.enable(_plugin, review: true);
      await reviewing.future;
      expect(closed, isEmpty, reason: 'The host needs the session grants.');
      final stop = duringReview == 'stop';
      final stopping = stop ? owner.stop() : null;
      if (duringReview == 'replace session') {
        await account.close();
        expect(await account.signIn({}), isTrue);
        expect(account.session, isNot(session));
        sequence = 0;
        await owner.enable(_plugin);
        expect(await owner.consent(1, [_permission]), isTrue);
        reply.complete();
        await review;
        expect(owner.isActive(_plugin), isTrue);
        expect(closed, isEmpty, reason: 'Widget 1 belongs to a new session.');
        await account.close();
        return;
      }
      reply.complete();
      await review;
      await stopping;
      expect(account.session, session);
      if (!stop && !rejected) {
        expect(owner.consentReview?.granted, {_permission});
        expect(closed, isEmpty);
        await owner.stop();
      }
      expect(closed, [rejected ? 1 : 4]);
      if (!stop && rejected) expect(owner.error, _failure);
      expect(owner.busy, isFalse);
      expect(owner.view, isNull);
      await account.close();
    });
  }
}
