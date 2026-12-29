import 'package:ekdys_client/plugin_package.dart';

import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/platform/account_platform.dart';
import 'package:ekdys_client/platform/server_profile_platform.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/server_connection.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  test(
    'native server profiles cancel, drain and recover without a CLI',
    () async {
      const channel = MethodChannel('app.ekdys/server-profile');
      final requests = <int>[];
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final reply = Completer<String>();
      final cancellation = Completer<void>();
      const origin = 'https://fixture.example.test';
      const receipt = '{"status":"server_profile"}';
      final profile = utf8.encode('{}');
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'available') return true;
        if (call.method == 'cancel') {
          expect(call.arguments, requests.single);
          cancellation.complete();
          return null;
        }
        expect(call.method, 'inspect');
        requests.add(call.arguments['request'] as int);
        expect(call.arguments['profile'], profile);
        if (call.arguments['expectedOrigin'] != null) {
          expect(call.arguments['expectedOrigin'], origin);
          expect(call.arguments['discoverServices'], isTrue);
          return reply.future;
        }
        expect(call.arguments['discoverServices'], isFalse);
        return receipt;
      });
      final runtime = CliConnection(
        profileTransport: await ServerProfilePlatform.detect(),
      );
      addTearDown(runtime.dispose);
      expect(runtime.serverProfileAvailable, isTrue);
      final pending = runtime.requestServerProfile(
        profile,
        check: ServerProfileCheck(),
        expectedOrigin: origin,
        discoverServices: true,
      );
      final cancelled = expectLater(
        pending,
        throwsA(
          isA<CliOperationError>().having(
            (error) => error.code,
            'code',
            'gui_request_cancelled',
          ),
        ),
      );
      final closing = runtime.close();
      await cancellation.future;
      await expectLater(
        runtime.requestServerProfile(
          profile,
          check: ServerProfileCheck(),
          discoverServices: false,
        ),
        throwsA(isA<CliOperationError>()),
      );
      reply.complete(receipt);
      await cancelled;
      await closing;
      expect(
        await runtime.requestServerProfile(
          profile,
          check: ServerProfileCheck(),
          discoverServices: false,
        ),
        jsonDecode(receipt),
      );
      expect(requests.toSet(), hasLength(2));
    },
  );

  test('cancellation belongs to one engine request across windows', () async {
    const channel = MethodChannel('app.ekdys/server-profile');
    final responses = <int, Completer<String>>{};
    final cancels = <int>[];
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'available') return true;
      if (call.method == 'cancel') {
        cancels.add(call.arguments as int);
        return null;
      }
      final id = call.arguments['request'] as int;
      expect(responses, isNot(contains(id)));
      return (responses[id] = Completer<String>()).future;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final first = CliConnection(
      profileTransport: await ServerProfilePlatform.detect(),
    );
    final next = CliConnection(
      profileTransport: await ServerProfilePlatform.detect(),
    );
    addTearDown(first.dispose);
    addTearDown(next.dispose);
    final check = ServerProfileCheck();
    final pending = first.requestServerProfile(
      utf8.encode('{}'),
      check: check,
      discoverServices: false,
    );
    final cancelled = expectLater(pending, throwsA(isA<CliOperationError>()));
    final active = next.requestServerProfile(
      utf8.encode('{}'),
      check: ServerProfileCheck(),
      discoverServices: false,
    );
    check.cancel();
    check.cancel();
    final closing = first.close();
    expect(cancels, [responses.keys.first]);
    expect(next.busy, isTrue);
    responses.values.first.completeError(PlatformException(code: 'failed'));
    await cancelled;
    await closing;
    responses.values.last.complete('{"status":"server_profile"}');
    expect(await active, {'status': 'server_profile'});
    expect(next.busy, isFalse);
  });

  test(
    'a runtime rejects invalid profile responses and remains reusable',
    () async {
      const channel = MethodChannel('app.ekdys/server-profile');
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      messenger.setMockMethodCallHandler(channel, (_) async => true);
      final runtime = CliConnection(
        profileTransport: await ServerProfilePlatform.detect(),
      );
      addTearDown(runtime.dispose);
      Future<Object> inspect() => runtime.requestServerProfile(
        utf8.encode('{}'),
        check: ServerProfileCheck(),
        discoverServices: false,
      );
      for (final value in [null, 1, '{"a":0,"a":1}', ' ' * 4097]) {
        messenger.setMockMethodCallHandler(channel, (_) async => value);
        await expectLater(inspect(), throwsFormatException);
        expect(runtime.busy, isFalse);
      }
      messenger.setMockMethodCallHandler(channel, null);
      await expectLater(
        inspect(),
        throwsA(
          isA<CliOperationError>().having(
            (e) => e.code,
            'code',
            'server_runtime_unavailable',
          ),
        ),
      );
      messenger.setMockMethodCallHandler(
        channel,
        (_) async => '{"status":"server_profile"}',
      );
      expect(await inspect(), {'status': 'server_profile'});
    },
  );

  test(
    'close coalesces and reserves the account until the probe drains',
    () async {
      final runtime = TestServerRuntime();
      final account = AccountConnection(
        capabilities: const {},
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(account.dispose);
      await account.saveServer(runtime.origin, utf8.encode('{}'));
      final started = Completer<void>();
      final finish = Completer<void>();
      runtime.beforeCheck = () {
        started.complete();
        return finish.future;
      };
      final checking = account.recheckConnection();
      await started.future;
      final closing = account.close();
      expect(account.close(), same(closing));
      expect(account.canCheck, isFalse);
      expect(await account.restoreServer(), isFalse);
      finish.complete();
      expect(await checking, isFalse);
      await closing;
      expect(account.canCheck, isTrue);
      expect(account.profileStatus, ServerStatus.saved);
      runtime.beforeCheck = null;
      expect(await account.recheckConnection(), isTrue);
    },
  );

  test(
    'replacement reads wait for an already submitted profile write',
    () async {
      final started = Completer<void>();
      final write = Completer<void>();
      final storage = TestServerPreferences(
        beforeWrite: () {
          started.complete();
          return write.future;
        },
      );
      AccountConnection connect(TestServerPreferences preferences) =>
          AccountConnection(
            capabilities: testAccountCapabilities,
            runtime: TestServerRuntime(),
            storage: preferences,
          );
      final old = connect(storage);
      addTearDown(old.dispose);
      final saving = old.saveServer(null, utf8.encode('{}'));
      await started.future;
      final next = connect(storage);
      addTearDown(next.dispose);
      final restoring = next.restoreServer();
      await Future<void>.delayed(Duration.zero);
      final waiting = next.busy;
      write.complete();
      expect(await saving, isFalse);
      expect(await restoring, isTrue);
      expect(waiting, isTrue);
      expect(next.canVerifyProfile, isTrue);
      expect(storage.profile, '{}');
    },
  );

  test('retirement prevents queued reads and deletions', () async {
    final runtime = TestServerRuntime();
    final storage = TestServerPreferences();
    AccountConnection connect() => AccountConnection(
      capabilities: const {},
      runtime: runtime,
      storage: storage,
    );
    final previous = connect();
    await previous.saveServer(runtime.origin, utf8.encode('{}'));
    final forgetting = previous.forget();
    previous.dispose();
    await forgetting;
    expect(storage.profile, '{}');

    final next = connect();
    final restoring = next.restoreServer();
    next.dispose();
    expect(await restoring, isFalse);
    expect(runtime.checks, [null]);
  });

  test('closing before a scheduled probe leaves the profile saved', () async {
    final runtime = TestServerRuntime();
    final account = AccountConnection(
      capabilities: const {},
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    addTearDown(account.dispose);
    await account.saveServer(runtime.origin, utf8.encode('{}'));
    final checking = account.recheckConnection();
    await account.close();
    expect(await checking, isFalse);
    expect(account.profileStatus, ServerStatus.saved);
    expect(runtime.checks, [null]);
  });

  test('a late shared pipe response cannot confirm a retired import', () async {
    final runtime = _DelayedProfileRuntime();
    final storage = TestServerPreferences();
    final account = AccountConnection(
      capabilities: const {},
      runtime: runtime,
      storage: storage,
    );
    final saving = account.saveServer(
      runtime.origin,
      utf8.encode('{}'),
      confirm: (_) => fail('retired account requested confirmation'),
    );
    await runtime.started.future;
    account.dispose();
    runtime.finish.complete();
    expect(await saving, isFalse);
    expect(storage.profile, isNull);
  });

  test('handoff discards pending session capability checks', () async {
    const channel = AccountPlatform.channel;
    final reply = Completer<bool>();
    messenger.setMockMethodCallHandler(channel, (_) => reply.future);
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    AccountChannel bind() {
      final adapter = AccountChannel(
        const {},
        () => 1,
        onSubmitted: (_, _) async {},
        onEnded: (_) {},
        onStorageIssue: (_, _) {},
        retire: () => false,
      );
      addTearDown(adapter.dispose);
      return adapter;
    }

    final old = bind();
    final setup = old.canSetUpSession();
    final verified = old.verifySavedSession(1);
    final next = bind();
    reply.complete(true);
    expect(await setup, isFalse);
    expect(await verified, isFalse);
    expect(await next.canSetUpSession(), isTrue);
    expect(await next.verifySavedSession(1), isTrue);
  });
}

class _DelayedProfileRuntime extends TestServerRuntime {
  final started = Completer<void>();
  final finish = Completer<void>();

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    started.complete();
    await finish.future;
    return super.request(
      operation,
      fields,
      body: body,
      beforeSend: beforeSend,
      onProgress: onProgress,
    );
  }
}
