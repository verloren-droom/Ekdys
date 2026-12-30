import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/server_limits.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/server/server_management_panel.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/server_connection.dart';

final _defaults = {
  for (final field in RuntimeLimit.values) field.name: field.index + 10,
};

void main() {
  test('runtime policy binds canonical limits to the observed revision', () {
    final all = {
      for (final field in RuntimeLimit.values) field.name: maxServerUint32,
    };
    final scope = '1' * 64;
    ServerRuntimePolicy parse(
      Object? limits, [
      int revision = 7,
      String? binding,
    ]) => ServerRuntimePolicy.parse({
      'scope': binding ?? scope,
      'limits': limits,
      'defaults': _defaults,
      'revision': revision,
    });
    final policy = parse(all);
    expect(policy.toWire(), all);
    expect(policy.withLimits({}).toWire(), isEmpty);
    expect(() => policy.defaults.clear(), throwsUnsupportedError);
    ServerRuntimePolicy withDefaults(Object? defaults) =>
        ServerRuntimePolicy.parse({
          'scope': scope,
          'revision': 7,
          'limits': all,
          'defaults': defaults,
        });
    expect(
      withDefaults({..._defaults, 'workers': 42}).confirms(policy),
      isTrue,
    );
    for (final defaults in [
      null,
      {},
      {..._defaults}..remove('workers'),
      {..._defaults, 'workers': 0},
      {..._defaults, 'outboundQueue': 1},
      {..._defaults, 'newBudget': 3},
    ]) {
      expect(() => withDefaults(defaults), throwsFormatException);
    }
    expect(parse(all, 8).confirms(policy), isTrue);
    expect(parse(all, 9).confirms(policy), isFalse);
    expect(parse(all, 7, '2' * 64).confirms(policy), isFalse);
    expect(() => parse(all, 7, 'not-a-scope'), throwsFormatException);
    expect(
      () => ServerRuntimePolicy.parse({'limits': all, 'revision': 7}),
      throwsFormatException,
    );
    expect(parse({}, 8).confirms(policy), isFalse);
    expect(() => policy.limits.clear(), throwsUnsupportedError);
    for (final invalid in [
      null,
      [],
      {'unknown': 1},
      {'workers': true},
      {'workers': null},
      {'workers': 0},
      {'outboundQueue': 1},
      {'actorQueue': maxServerUint32 + 1},
    ]) {
      expect(() => parse(invalid), throwsFormatException);
    }
    expect(() => parse({}, -1), throwsFormatException);
    expect(() => parse({}, maxServerUint32 + 1), throwsFormatException);
  });

  test('clearing a limit preserves independent changes and detects concurrent edits', () {
    final review = reviewRuntimeChanges(
      {RuntimeLimit.workers: 4, RuntimeLimit.actorQueue: 64},
      {RuntimeLimit.messagesPerSecond: 20},
      {
        RuntimeLimit.workers: 6,
        RuntimeLimit.actorQueue: 64,
        RuntimeLimit.selectionWorkers: 2,
      },
    );
    expect(review.conflicts, {RuntimeLimit.workers});
    expect(review.merged, {
      RuntimeLimit.workers: 6,
      RuntimeLimit.selectionWorkers: 2,
      RuntimeLimit.messagesPerSecond: 20,
    });
  });

  testWidgets(
    'runtime editor resizes, validates and reconciles without replay',
    (tester) async {
      final runtime = TestServerRuntime()
        ..passwordOnly = true
        ..administrator = true;
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(account.dispose);
      final s = ClientStrings.resolve(const Locale('zh'));
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      const channel = MethodChannel('app.ekdys/account');
      final status = {
        'state': 'ready',
        'generation': 1,
        'plugins': {
          'application': {
            'id': 'dev.test.server',
            'state': 'enabled',
            'administration': false,
          },
        },
        'packageSelection': null,
        'resources': null,
        'userDirectory': true,
      };
      var revision = 0, writes = 0;
      var scope = '1' * 64;
      var limits = <String, int>{};
      var failRead = false, throttle = false;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'signInAdministrator') {
          return {
            'id': 'user:abcdef0123456789abcdef0123456789',
            'role': 'administrator',
            'status': status,
          };
        }
        if (call.method != 'manageAdministrator') return null;
        final action = call.arguments['action'];
        if (action == 'status') return status;
        final change = action['runtime-policy'] as Map;
        if (throttle) {
          return {
            'state': 'rejected',
            'code': 'management_rate_limited',
            'retryAfterMs': 1001,
          };
        }
        if (change['operation'] == 'set') {
          expect(
            change.keys,
            unorderedEquals(['operation', 'scope', 'revision', 'limits']),
          );
          expect(change['revision'], revision);
          expect(change['scope'], scope);
          writes++;
          if (writes == 4) {
            scope = '2' * 64;
            limits = {'workers': 9};
            return {'state': 'rejected', 'code': 'runtime_policy_changed'};
          }
          revision++;
          if (writes == 1) {
            limits = {'workers': 6, 'actorQueue': 37};
            return {'state': 'rejected', 'code': 'runtime_policy_changed'};
          }
          limits = Map<String, int>.from(change['limits']);
          if (writes == 2) {
            failRead = true;
            throw PlatformException(code: 'account_management_unknown');
          }
        } else {
          expect(change, {'operation': 'read'});
          if (failRead) {
            throw PlatformException(code: 'account_management_timeout');
          }
        }
        return {
          'scope': scope,
          'revision': revision,
          'limits': limits,
          'defaults': _defaults,
        };
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await account.saveServer(runtime.origin, Uint8List.fromList([123, 125]));
      expect(await account.signIn(s.signInLabels), isTrue);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(360, 640);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ServerManagementPanel(
              connection: account,
              strings: s,
              page: ClientPage.serverManagement,
              onOpen: (_) {},
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      Future<void> tap(Finder target) async {
        await tester.ensureVisible(target);
        await tester.pumpAndSettle();
        await tester.tap(target);
        await tester.pumpAndSettle();
      }

      Future<void> enter(RuntimeLimit field, String value) async {
        final target = find.byKey(ValueKey(field));
        await tester.ensureVisible(target);
        await tester.enterText(target, value);
        await tester.pumpAndSettle();
      }

      final save = find.widgetWithText(FilledButton, s.save);
      await tap(find.byKey(const ValueKey('open-runtime-policy')));
      final help = find.byTooltip(s.serverRuntimeHint);
      final heading = find.descendant(
        of: find.byType(AlertDialog),
        matching: find.text(s.serverRuntimePolicy),
      );
      expect(find.text(s.serverRuntimeHint), findsNothing);
      for (final width in [980.0, 360.0]) {
        tester.view.physicalSize = Size(width, 640);
        await tester.pumpAndSettle();
        final text = tester.getRect(heading);
        final button = tester.getRect(
          find.ancestor(of: help, matching: find.byType(IconButton)),
        );
        expect(button.left, closeTo(text.right, 1));
        expect(button.center.dy, closeTo(text.center.dy, 1));
        await tap(help);
        expect(find.text(s.serverRuntimeHint), findsOneWidget);
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
        expect(find.text(s.serverRuntimeHint), findsNothing);
        expect(writes, 0);
      }
      for (final field in RuntimeLimit.values) {
        final editor = tester.widget<TextField>(find.byKey(ValueKey(field)));
        expect(editor.controller!.text, isEmpty);
        expect(
          editor.decoration!.hintText,
          s.serverRuntimeAutomatic(_defaults[field.name]!),
        );
      }
      expect(tester.widget<FilledButton>(save).onPressed, isNull);
      await enter(RuntimeLimit.outboundQueue, '1');
      expect(
        find.text(s.serverRuntimeInvalid(minimum: 2, maximum: maxServerUint32)),
        findsOneWidget,
      );
      expect(tester.widget<FilledButton>(save).onPressed, isNull);
      await enter(RuntimeLimit.outboundQueue, '2');
      await enter(RuntimeLimit.workers, '3');
      final workers = find.byKey(const ValueKey(RuntimeLimit.workers));
      final selection = find.byKey(
        const ValueKey(RuntimeLimit.selectionWorkers),
      );
      final editor = find.descendant(
        of: workers,
        matching: find.byType(EditableText),
      );
      for (final size in [const Size(980, 900), const Size(360, 640)]) {
        tester.view.physicalSize = size;
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
        final input = tester.widget<EditableText>(editor);
        expect(input.focusNode.hasFocus, isTrue);
        expect(input.controller.text, '3');
        final first = tester.getTopLeft(workers);
        final second = tester.getTopLeft(selection);
        if (size.width > size.height) {
          expect(first.dy, second.dy);
          expect(first.dx, lessThan(second.dx));
        } else {
          expect(first.dx, second.dx);
          expect(first.dy, lessThan(second.dy));
        }
      }
      await tap(save);
      expect(find.text(s.serverRuntimeHint), findsNothing);
      expect(find.text(s.serverNetworkChanged).hitTestable(), findsOneWidget);
      expect(find.text(s.serverNetworkCurrentValue('6')), findsOneWidget);
      expect(find.text(s.serverNetworkDraftValue('3')), findsOneWidget);
      expect(tester.widget<FilledButton>(save).onPressed, isNull);
      await tap(find.text(s.serverNetworkUseEdits));
      await tap(save);
      expect(writes, 2);
      expect(limits, {'workers': 3, 'actorQueue': 37, 'outboundQueue': 2});
      expect(
        find.text(s.serverNetworkReadFailed).hitTestable(),
        findsOneWidget,
      );
      failRead = false;
      await tap(find.text(s.serverNetworkRetry));
      expect(find.text(s.serverNetworkVerified), findsOneWidget);
      expect(writes, 2);
      await tap(find.text(s.serverRuntimeReset));
      await tap(save);
      expect(writes, 3);
      expect(limits, isEmpty);
      expect(find.byType(AlertDialog), findsNothing);
      // Same revision, different directory. No part of the old draft is valid.
      await tap(find.byKey(const ValueKey('open-runtime-policy')));
      await enter(RuntimeLimit.selectionWorkers, '5');
      await tap(save);
      expect(find.text(s.serverNetworkScopeChanged), findsOneWidget);
      expect(tester.widget<TextField>(workers).controller!.text, '9');
      expect(tester.widget<TextField>(selection).controller!.text, isEmpty);
      expect(tester.widget<FilledButton>(save).onPressed, isNull);
      await enter(RuntimeLimit.actorQueue, '17');
      throttle = true;
      await tap(save);
      expect(find.text(s.accountManagementRateLimited(2)), findsOneWidget);
      expect(writes, 4);
      await tester.pump(const Duration(seconds: 2));
      throttle = false;
      await tap(save);
      expect(writes, 5);
      expect(limits, {'workers': 9, 'actorQueue': 17});
      expect(find.byType(AlertDialog), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );
}
