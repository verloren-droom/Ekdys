import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/https_request.dart';
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/platform/request_transport.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/plugins/https_credential_dialog.dart';
import 'package:ekdys_client/workspace_owners.dart';
import 'package:flutter/services.dart' show MethodChannel;
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

const _lifetime = Duration(seconds: 10);
const _origin = 'https://example.net';
const _path = '/v1/{object}:use';
const _catalog = '$_origin/v1/catalog';
const _selected = '$_origin/v1/test:use';
const _ok = {'status': 'ok', 'text': '{"body":[],"truncated":false}'};
final _package = 'a' * 64;

Map<String, dynamic> _preview(String mode) {
  final select = mode == 'select' || mode == 'send';
  return {
    'mode': mode,
    'scope': 'test',
    'recipient': select ? _selected : _catalog,
    'label': select ? 'test' : 'Catalog',
    'binding': _path,
    'authentication': 'bearer',
    if (select) 'excerpts': true,
    if (mode == 'configure') 'credentialCheck': true,
  };
}

final class _Transport implements RequestTransport {
  _Transport(this.mode);
  final String mode;
  int starts = 0, submissions = 0, cancellations = 0, closes = 0;
  Map<String, dynamic>? control;
  Map<String, dynamic>? reply;
  Completer<Map<String, dynamic>>? pending;
  List<Uint8List>? submitted;
  Completer<void>? closing;

  Future<RequestTransport?> launch(
    bool Function() current,
    void Function() disconnected,
  ) async {
    expect(current(), isTrue);
    starts++;
    return this;
  }

  @override
  Future<Map<String, dynamic>> preview(Map<String, dynamic> control) async {
    this.control = control;
    return _preview(mode);
  }

  @override
  Future<void> waitForSuccess() async => expect(mode, 'select');

  @override
  Future<Map<String, dynamic>> submit(List<Uint8List> blocks) async {
    submissions++;
    submitted = blocks;
    if (pending case final operation?) return operation.future;
    return reply ?? _ok;
  }

  @override
  void cancel() => cancellations++;

  @override
  Future<void> close() async {
    closes++;
    await closing?.future;
  }
}

final class _RequestRuntime extends CliConnection {
  _RequestRuntime(this.requestLauncher) {
    status = RuntimeStatus.ready;
    capabilities = {'widget.echo'};
  }

  @override
  final RequestLauncher requestLauncher;
  int _sequence = 0;

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    final id = ++_sequence;
    if (operation == 'plugin_enable') {
      return {
        'sequence': id,
        'widgetId': id,
        'status': 'view',
        'plugin': 'dev.test.p$id',
        'revision': 1,
        'lifetimeSeconds': 1800,
        'view': {
          'text': 'Workspace',
          'actions': [
            {'id': 'configure', 'label': 'Configure', 'https': '{}'},
            {'id': 'read', 'label': 'Read', 'device': 'client.clipboard.read'},
          ],
        },
      };
    }
    expect(operation, 'action');
    final https = fields['action'] == 'configure';
    return {
      'sequence': id,
      'widgetId': fields['widgetId'],
      'revision': fields['revision'],
      'status': 'device_request',
      'request': id.toRadixString(16).padLeft(32, '0'),
      'capability': https ? httpsRequestOperation : 'client.clipboard.read',
      'timeoutMs': _lifetime.inMilliseconds,
      if (https) ...{'text': '{}', 'package': _package},
    };
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late HttpsRequestSession session;
  late Duration remaining;
  late Uint8List key;
  setUp(() {
    session = HttpsRequestSession();
    remaining = _lifetime;
    key = utf8.encode('synthetic-key');
  });
  tearDown(() async {
    session.clear();
    await session.closeActive();
  });

  testWidgets('an overlong paste cannot save a shortened HTTPS key', (
    tester,
  ) async {
    final strings = ClientStrings.resolve(const Locale('en'));
    await tester.pumpWidget(const MaterialApp(home: Scaffold()));
    final cancelled = Completer<void>();
    final result = showHttpsCredential(
      tester.element(find.byType(Scaffold)),
      strings,
      (package: _package, scope: 'test', recipient: _catalog, label: 'Catalog'),
      _selected,
      cancelled.future,
    );
    await tester.pumpAndSettle();
    final field = find.byType(TextField);
    final save = find.widgetWithText(FilledButton, strings.save);
    await tester.enterText(field, 'x' * (maxHttpsCredentialBytes + 1));
    await tester.pumpAndSettle();
    expect(tester.widget<FilledButton>(save).onPressed, isNull);
    expect(
      find.text(strings.httpsCredentialInvalid(maxHttpsCredentialBytes)),
      findsOneWidget,
    );
    await tester.enterText(field, 'x' * maxHttpsCredentialBytes);
    await tester.pumpAndSettle();
    expect(tester.widget<FilledButton>(save).onPressed, isNotNull);
    cancelled.complete();
    await tester.pumpAndSettle();
    expect(await result, isNull);
  });

  HttpsRequestCall begin() => session.begin(() => remaining);

  Future<HttpsRequestCall> prepare(
    _Transport transport, {
    LocalExcerpt? excerpt,
  }) async {
    final call = begin();
    final result = await call.prepare(
      transport.launch,
      _package,
      '{}',
      transport.mode == 'send' ? 'hello' : null,
      (_, _, _, _) async => key,
      excerpt,
    );
    expect(result, {'status': 'authorized'});
    return call;
  }

  Future<void> accept(String mode) async {
    final call = await prepare(_Transport(mode));
    expect((await call.perform(_lifetime))['status'], 'ok');
    call.accept();
    await call.close();
  }

  test('expired and cancelled calls cannot start a child', () async {
    final transport = _Transport('configure');
    remaining = Duration.zero;
    final expired = begin();
    expect(
      await expired.prepare(transport.launch, _package, '{}', null, null),
      {'status': 'timeout'},
    );
    remaining = _lifetime;
    final cancelled = begin()..cancel();
    expect(
      await cancelled.prepare(transport.launch, _package, '{}', null, null),
      {'status': 'cancelled'},
    );
    expect(transport.starts, 0);
    await expired.close();
    await cancelled.close();
  });

  test('late launch drains once and cannot clear a replacement', () async {
    final transport = _Transport('configure');
    final launched = Completer<RequestTransport>();
    final previous = begin();
    final preparing = previous.prepare(
      (_, _) => launched.future,
      _package,
      '{}',
      null,
      null,
    );
    final closing = previous.close();
    expect(previous.close(), same(closing));
    expect(await preparing, {'status': 'cancelled'});
    final current = begin();
    launched.complete(transport);
    await closing;
    expect(transport.control, isNull);
    expect(transport.closes, 1);
    session.cancel();
    expect(current.current, isFalse);
  });

  test('late approval is wiped even after the workspace is gone', () async {
    final transport = _Transport('configure');
    final prompt = Completer<void>();
    final reply = Completer<Uint8List>();
    final call = begin();
    final preparing = call.prepare(transport.launch, _package, '{}', null, (
      target,
      budget,
      cancelled,
      recipient,
    ) {
      expect(target.recipient, _catalog);
      expect(recipient, '$_origin$_path');
      expect(budget, lessThan(_lifetime));
      prompt.complete();
      return reply.future;
    });
    await prompt.future;
    session.clear();
    expect(await preparing, {'status': 'cancelled'});
    await call.close();
    reply.complete(key);
    await Future<void>.delayed(Duration.zero);
    expect(key, everyElement(0));
    expect(transport.submissions, 0);
    expect(transport.cancellations, 1);
    expect(transport.closes, 1);
  });

  test(
    'authorization cannot extend the original deadline or submit at zero',
    () async {
      for (final expiredHost in [false, true]) {
        remaining = _lifetime;
        key = utf8.encode('synthetic-key');
        final transport = _Transport('configure');
        final call = await prepare(transport);
        if (expiredHost) remaining = Duration.zero;
        final grant = expiredHost ? _lifetime : Duration.zero;
        expect(await call.perform(grant), {'status': 'timeout'});
        expect(transport.submissions, 0);
        expect(key, everyElement(0));
        expect(transport.cancellations, 1);
        await call.close();
      }
    },
  );

  test(
    'a deadline crossed during consent clears the unsubmitted key',
    () async {
      final transport = _Transport('configure');
      final call = begin();
      final result = await call.prepare(
        transport.launch,
        _package,
        '{}',
        null,
        (_, _, _, _) async {
          remaining = Duration.zero;
          return key;
        },
      );
      expect(result, {'status': 'timeout'});
      expect(key, everyElement(0));
      expect(transport.submissions, 0);
    },
  );

  testWidgets('the preparation timer does not cancel an authorized request', (
    tester,
  ) async {
    final transport = _Transport('configure')..pending = Completer();
    final call = await prepare(transport);
    final running = call.perform(_lifetime);
    expect(transport.submissions, 1);
    // Past the preview deadline but still within the host's execution budget.
    await tester.pump(const Duration(milliseconds: 9700));
    expect(transport.cancellations, 0);
    transport.pending!.complete(_ok);
    expect(await running, _ok);
    await expectLater(call.perform(_lifetime), throwsStateError);
    call.accept();
    await call.close();
    expect(key, isNot(everyElement(0)));
    await accept('read');
    session.clear();
    expect(key, everyElement(0));
  });

  testWidgets('an expired POST is unknown and a late receipt is ignored', (
    tester,
  ) async {
    await accept('configure');
    await accept('select');
    final transport = _Transport('send')..pending = Completer();
    final call = await prepare(transport);
    final result = call.perform(const Duration(milliseconds: 500));
    await tester.pump(const Duration(milliseconds: 301));
    expect(await result, {'status': 'unknown'});
    expect(transport.cancellations, 1);
    expect(transport.submissions, 1);
    transport.pending!.complete(_ok);
    await tester.pump();
    expect(await call.perform(_lifetime), {'status': 'unknown'});
    expect(transport.submissions, 1);
    await call.close();
  });

  testWidgets('preparation timeout releases a prompt that completes later', (
    tester,
  ) async {
    final transport = _Transport('configure');
    final prompt = Completer<Uint8List>();
    final call = begin();
    final pending = call.prepare(
      transport.launch,
      _package,
      '{}',
      null,
      (_, _, _, _) => prompt.future,
    );
    await tester.pump();
    await tester.pump(_lifetime);
    expect(await pending, {'status': 'timeout'});
    await call.close();
    prompt.complete(key);
    await tester.pump();
    expect(key, everyElement(0));
    expect(transport.submissions, 0);
    expect(transport.cancellations, 1);
  });

  test(
    'a rejected replacement never displaces a verified credential',
    () async {
      await accept('configure');
      final accepted = key;
      key = utf8.encode('rejected-key');
      final replacement = _Transport('configure')
        ..reply = {'status': 'ok', 'text': 'rejected-key'};
      final call = await prepare(replacement);
      expect(await call.perform(_lifetime), {
        'status': 'failed',
        'code': 'https_confirmation_invalid',
      });
      call.accept();
      await call.close();
      expect(key, everyElement(0));
      final read = _Transport('read');
      final reading = await prepare(read);
      expect(await reading.perform(_lifetime), _ok);
      expect(read.submitted![1], same(accepted));
      await reading.close();
    },
  );

  test(
    'unconfirmed POST is never replayed, and the excerpt buffer is erased',
    () async {
      await accept('configure');
      await accept('select');
      final excerpt = LocalExcerpt(
        session.excerptRecipient!,
        'private.txt',
        4,
        'synthetic',
      );
      final transport = _Transport('send')..pending = Completer();
      final call = await prepare(transport, excerpt: excerpt);
      final sending = call.perform(_lifetime);
      expect(transport.submissions, 1);
      expect(jsonEncode(transport.control), isNot(contains('private.txt')));
      final bytes = transport.submitted!.last;
      expect(utf8.decode(bytes), 'synthetic');
      call.cancel();
      expect(await sending, {'status': 'unknown'});
      expect(await call.perform(_lifetime), {'status': 'unknown'});
      expect(transport.submissions, 1);
      transport.pending!.complete(_ok);
      await call.close();
      expect(bytes, everyElement(0));
    },
  );

  for (final failed in [false, true]) {
    test(
      'exit drains all siblings and closes the shared CLI once (failure $failed)',
      () async {
        const channel = MethodChannel('app.ekdys/device');
        final messenger =
            TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
        final authorized = Completer<Object>();
        final release = Completer<void>();
        var cancels = 0;
        messenger.setMockMethodCallHandler(channel, (call) async {
          if (call.method == 'available') return true;
          if (call.method == 'authorize') return authorized.future;
          expect(call.method, 'cancel');
          cancels++;
          await release.future;
          return null;
        });
        addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
        final transport = _Transport('configure')..closing = Completer<void>();
        final runtime = _RequestRuntime(transport.launch);
        final main = ClientBridge(connection: runtime)
          ..httpsCredential = (_, _, cancelled, _) async {
            await cancelled;
            return null;
          }
          ..confirmDevice = (_, _, _, _) async => true;
        final remote = ClientBridge.forWindow(main);
        final device = ClientBridge.forWindow(main);
        final owners = WorkspaceOwners((_) {})
          ..add(main)
          ..add(remote)
          ..add(device);
        addTearDown(owners.dispose);
        await remote.enable(
          InstalledPlugin('dev.test.p1', '0.1.1', 'a' * 64, true),
        );
        await device.enable(
          InstalledPlugin('dev.test.p2', '0.1.1', 'b' * 64, true),
        );
        final requests = [
          remote.dispatch(remote.view!.actions.first),
          device.dispatch(device.view!.actions.last),
        ];
        await pumpEventQueue();
        expect(transport.starts, 1);
        final closing = owners.close();
        expect(owners.close(), same(closing));
        var done = false;
        final checked = expectLater(
          closing,
          failed ? throwsStateError : completes,
        ).whenComplete(() => done = true);
        await pumpEventQueue();
        expect(runtime.generation, 1);
        expect(transport.closes, 1);
        expect(cancels, 1);
        owners.releaseUnused({});
        expect(owners.all, [main, remote, device]);
        expect(done, isFalse);
        if (failed) {
          transport.closing!.completeError(
            StateError('synthetic_cleanup_failure'),
          );
        } else {
          transport.closing!.complete();
        }
        await pumpEventQueue();
        expect(done, isFalse);
        release.complete();
        await checked;
        authorized.complete({'status': 'authorized'});
        await Future.wait(requests);
        owners.releaseUnused({});
        expect(owners.all, [main]);
        expect(runtime.generation, 1);
      },
    );
  }

  test('bridge close waits for one outstanding request cleanup', () async {
    final transport = _Transport('configure')..closing = Completer();
    final bridge = ClientBridge(httpsSession: session);
    addTearDown(bridge.dispose);
    final call = await prepare(transport);
    var closed = false;
    final closing = bridge.close().then((_) => closed = true);
    await Future<void>.delayed(Duration.zero);
    expect(transport.closes, 1);
    expect(closed, isFalse);
    expect(key, everyElement(0));
    transport.closing!.complete();
    await closing;
    await call.close();
    expect(transport.closes, 1);
  });

  const cli = String.fromEnvironment('EKDYS_TEST_CLI');
  if (cli.isNotEmpty) {
    test('real CLI previews the target and stops before credentials', () async {
      final call = begin();
      final argument = _preview('configure')
        ..remove('credentialCheck')
        ..['response'] = ['/data/*/id'];
      var prompted = false;
      final result = await call.prepare(
        (current, disconnected) => openRequestTransport(
          cli,
          verify: false,
          current: current,
          disconnected: disconnected,
        ),
        _package,
        jsonEncode(argument),
        null,
        (target, _, _, _) async {
          prompted = true;
          expect(target.recipient, _catalog);
          return null;
        },
      );
      expect(prompted, isTrue);
      expect(result, {'status': 'cancelled'});
      await call.close();
    });
  }
}
