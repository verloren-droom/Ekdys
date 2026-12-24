import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/account/account_capability.dart';
import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/cli_connection.dart' show CliOperationError;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/server_connection.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('app.ekdys/account');
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const traffic = {'uploaded': 4, 'downloaded': 7, 'elapsedMicros': 12};
  const login = {
    'id': 'user:1234567890abcdef1234567890abcdef',
    'traffic': traffic,
  };
  const profile = {
    'nickname': 'Current',
    'mailbox': 'user@example.com',
    'traffic': traffic,
    'moderation': {
      'avatar': 'published',
      'nickname': 'published',
      'avatarWait': 0,
      'nicknameWait': 0,
      'submission': null,
    },
  };
  tearDown(() => messenger.setMockMessageHandler(channel.name, null));

  Future<AccountConnection> open({bool desktop = false}) async {
    final runtime = TestServerRuntime(pluginDirectory: '/test/library')
      ..passwordOnly = true;
    final account = AccountConnection(
      capabilities: {
        ...testAccountCapabilities,
        if (desktop) AccountCapability.jsonPayloads,
      },
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    addTearDown(account.dispose);
    await account.saveServer(runtime.origin, utf8.encode('{}'));
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'signIn') return desktop ? jsonEncode(login) : login;
      return null;
    });
    expect(await account.signIn({}), isTrue);
    return account;
  }

  Matcher failure(String code) => throwsA(
    isA<AccountFailure>()
        .having((e) => e.code, 'code', code)
        .having((e) => e.completed, 'completed', isNull)
        .having((e) => e.retryAfter, 'retryAfter', isNull),
  );

  test('only stable account codes cross the native boundary', () async {
    final account = await open();
    for (final (code, expected) in [
      ('account_password_rejected', 'account_password_rejected'),
      ('account_storage_failed', 'account_storage_failed'),
      ('error at /private/file', 'account_password_change_unknown'),
    ]) {
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'cancel') return null;
        throw PlatformException(
          code: code,
          message: 'private message',
          details: {'completed': 3, 'retryAfterMs': 700},
        );
      });
      await expectLater(account.changePassword({}), failure(expected));
    }
  });

  test(
    'a missing account method cannot escape as a platform exception',
    () async {
      final account = await open();
      messenger.setMockMethodCallHandler(channel, null);
      await expectLater(
        account.checkSession(),
        failure('account_connection_failed'),
      );
      expect(account.session, isNull);
      // This account has a recent login. Its removal still needs confirmation.
      await expectLater(
        account.forget(),
        failure('server_profile_store_failed'),
      );
      expect(account.canForget, isTrue);
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'forgetRecentLogin') return null;
        throw MissingPluginException();
      });
      await account.forget();
      expect(account.canForget, isFalse);
    },
  );

  test('a late native error is discarded after a connection handoff', () async {
    final previous = await open();
    final started = Completer<void>();
    final reply = Completer<Object>();
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'cancel') return null;
      started.complete();
      return reply.future;
    });
    final check = previous.checkSession();
    await started.future;
    final next = await open();
    final owner = next.session;
    reply.completeError(PlatformException(code: 'account_connection_failed'));
    expect(await check, isFalse);
    expect(next.session, owner);
  });

  test('a delayed login write cannot replace a newer window history', () async {
    final storage = _HeldHistory();
    final runtime = TestServerRuntime()..passwordOnly = true;
    AccountConnection connect() {
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(account.dispose);
      return account;
    }

    const second = 'user:abcdef1234567890abcdef1234567890';
    var attempts = 0;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method != 'signIn') return null;
      return ++attempts == 1 ? login : {...login, 'id': second};
    });
    final previous = connect();
    await previous.saveServer(runtime.origin, utf8.encode('{}'));
    final first = previous.signIn({});
    await storage.writing.future;
    final next = connect();
    await next.restoreServer();
    final history = next.recentLogins();
    final signingIn = next.signIn({});
    await Future<void>.delayed(Duration.zero);
    storage.resume.complete();
    expect(await first, isFalse);
    expect(await signingIn, isTrue);
    expect((await history).map((entry) => entry.account), [login['id']]);
    expect((await next.recentLogins()).map((entry) => entry.account), [
      second,
      login['id'],
    ]);
  });

  test('confirmed rotation survives its own ended event', () async {
    final account = await open();
    messenger.setMockMethodCallHandler(channel, (call) async {
      await messenger.handlePlatformMessage(
        channel.name,
        channel.codec.encodeMethodCall(MethodCall('ended', account.session)),
        null,
      );
      return true;
    });
    expect(await account.changePassword({}), isTrue);
    expect(account.session, isNull);
  });

  for (final desktop in [false, true]) {
    test(
      'invalid rotation receipt cannot confirm or replay (JSON: $desktop)',
      () async {
        final account = await open(desktop: desktop);
        final calls = <String>[];
        messenger.setMockMethodCallHandler(channel, (call) async {
          calls.add(call.method);
          return call.method == 'changePassword' ? 1 : null;
        });
        await expectLater(
          account.changePassword({}),
          failure('account_password_change_unknown'),
        );
        expect(
          calls.where((method) => method == 'changePassword'),
          hasLength(1),
        );
        expect(account.session, isNull);
      },
    );

    test(
      'unacknowledged workspace action stays unknown (JSON: $desktop)',
      () async {
        final account = await open(desktop: desktop);
        final sent = <String>[];
        for (final reply in [null, 1, '{"broken":']) {
          messenger.setMockMethodCallHandler(channel, (call) async {
            if (call.method == 'workspace') sent.add(call.method);
            return reply;
          });
          await expectLater(
            account.workspace(account.session!, {'operation': 'action'}),
            throwsA(
              isA<CliOperationError>().having(
                (e) => e.code,
                'code',
                'account_workspace_unknown',
              ),
            ),
          );
        }
        expect(sent, hasLength(3));
      },
    );

    for (final outcome in ['delivered', 'invalid', 'retired']) {
      test('profile bytes are released when $outcome (JSON: $desktop)', () async {
        final account = await open(desktop: desktop);
        final pixels = Uint8List(2 + 64 * 64 * 4)..[1] = 100;
        pixels[2] = 239;
        pixels[5] = 255;
        final invalid = outcome == 'invalid';
        final envelope = channel.codec.encodeSuccessEnvelope(
          desktop
              ? [invalid ? '{' : jsonEncode(profile), pixels]
              : {...profile, if (invalid) 'extra': true, 'pixels': pixels},
        );
        final started = Completer<void>();
        final released = Completer<void>();
        messenger.setMockMessageHandler(channel.name, (message) async {
          final call = channel.codec.decodeMethodCall(message!);
          if (call.method != 'profile') {
            return channel.codec.encodeSuccessEnvelope(null);
          }
          started.complete();
          await released.future;
          return envelope;
        });
        final read = account.refreshProfile();
        await started.future;
        if (outcome == 'retired') await account.close();
        released.complete();
        if (invalid) {
          await expectLater(read, throwsFormatException);
        } else if (outcome == 'delivered') {
          expect(await read, isTrue);
          final frame = account.avatar!.frames.single;
          final data = await frame.image.toByteData();
          expect(data!.getUint8(0), 239);
        } else {
          expect(await read, isFalse);
          expect(account.avatar, isNull);
        }
        // The standard codec lends a view of this very envelope to the adapter.
        final raw = channel.codec.decodeEnvelope(envelope);
        final buffer = (desktop ? raw[1] : raw['pixels']) as Uint8List;
        expect(buffer.any((byte) => byte != 0), isFalse);
      });
    }
  }
}

class _HeldHistory extends TestServerPreferences {
  final writing = Completer<void>();
  final resume = Completer<void>();

  @override
  Future<void> setStringList(String key, List<String> value) async {
    if (!writing.isCompleted) {
      writing.complete();
      await resume.future;
    }
    await super.setStringList(key, value);
  }
}
