import 'dart:async';

import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/server/server_plugin_administration.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

Map<String, Object?> _description(String locale) => {
  'title': 'Title $locale',
  'sections': [
    {
      'label': 'Members $locale',
      'icon': 'people',
      'actions': ['members'],
      'rows': ['mute'],
    },
  ],
  'operations': [
    {
      'id': 'members',
      'label': 'List $locale',
      'search': {'label': 'Find $locale'},
    },
    <String, Object?>{
      'id': 'mute',
      'label': 'Mute $locale',
      'field': 'Account',
    },
  ],
  'labels': <String, String>{},
};

class _Administration {
  final calls = <String>[];
  final loaded = <bool>[];
  Completer<void>? describe;
  Completer<void>? write;
  bool confirm = false;
  bool changeOperation = false;
  bool current = true;

  Future<Map<String, Object?>> _command(Map<String, String> request) async {
    final operation = request['operation']!;
    final locale = request['locale'];
    calls.add(locale == null ? operation : '$operation $locale');
    switch (operation) {
      case 'describe':
        await describe?.future;
        final view = _description(locale!);
        final mute = (view['operations']! as List).last as Map;
        if (confirm) mute['confirm'] = true;
        if (changeOperation) mute['detail'] = true;
        return view;
      case 'members':
        return {
          'entries': ['alice', 'bob'],
        };
      case 'mute':
        expect(request['value'], 'alice');
        await write?.future;
        return {'status': 'updated'};
      default:
        fail(operation);
    }
  }

  Widget screen(String region, {bool busy = false}) => MaterialApp(
    home: Scaffold(
      body: SingleChildScrollView(
        child: ServerPluginAdministration(
          current: () => current,
          command: _command,
          busy: busy,
          allowImport: false,
          strings: ClientStrings.resolve(Locale('en', region)),
          onLoaded: loaded.add,
          showDetails: false,
          onOpenDetails: () => fail('unexpected details'),
        ),
      ),
    ),
  );
}

void main() {
  test('a description can never acknowledge a write', () {
    final receipt = {'status': 'committed', 'value': '{}'};
    expect(
      () => decodePluginCommand(receipt, readOnly: true),
      throwsFormatException,
    );
    expect(decodePluginCommand(receipt), isEmpty);
  });

  testWidgets('plugin edits validate the complete encoded command', (
    tester,
  ) async {
    final calls = <Map<String, String>>[];
    final s = ClientStrings.resolve(const Locale('en'));
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ServerPluginAdministration(
            current: () => true,
            command: (command) async {
              calls.add(command);
              if (command['operation'] != 'describe') {
                return {'entries': <String>[]};
              }
              final view = _description('en');
              final section = (view['sections']! as List).single as Map;
              section['actions'] = ['members', 'mute'];
              section['rows'] = <String>[];
              return view;
            },
            busy: false,
            allowImport: false,
            strings: s,
            showDetails: false,
            onOpenDetails: () => fail('unexpected details'),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Mute en'));
    await tester.pumpAndSettle();
    final field = find.byType(TextFormField);
    final save = find.widgetWithText(FilledButton, s.save);
    for (final text in ['名' * 50, '"' * 78]) {
      await tester.enterText(field, text);
      await tester.pumpAndSettle();
      expect(find.text(text), findsOneWidget);
      expect(find.text(s.managementValueTooLong), findsOneWidget);
      expect(tester.widget<FilledButton>(save).onPressed, isNull);
      expect(calls, hasLength(2));
    }
    final value = 'a' * 100;
    await tester.enterText(field, value);
    await tester.pumpAndSettle();
    await tester.tap(save);
    await tester.pumpAndSettle();
    expect(calls[2], {'operation': 'mute', 'value': value});
    expect(calls.last, {'operation': 'members'});
  });

  testWidgets('language changes refresh only the active description', (
    tester,
  ) async {
    final admin = _Administration();
    await tester.pumpWidget(admin.screen('US'));
    await tester.pumpAndSettle();
    expect(admin.loaded, [true]);
    await tester.enterText(find.byType(TextField), 'ali');
    await tester.pumpAndSettle();
    await tester.pumpWidget(admin.screen('GB'));
    await tester.pumpAndSettle();
    expect(admin.calls, ['describe en-US', 'members', 'describe en-GB']);
    expect(find.text('Title en-GB'), findsOneWidget);
    expect(find.text('ali'), findsOneWidget);
    expect(find.text('alice'), findsOneWidget);
    expect(find.text('bob'), findsNothing);
    expect(admin.loaded, [true]);
  });

  testWidgets(
    'collapse pending locale changes and discard stale descriptions',
    (tester) async {
      final admin = _Administration();
      await tester.pumpWidget(admin.screen('US', busy: true));
      await tester.pumpWidget(admin.screen('CA', busy: true));
      expect(admin.calls, isEmpty);
      final gate = admin.describe = Completer<void>();
      await tester.pumpWidget(admin.screen('CA'));
      await tester.pumpWidget(admin.screen('AU'));
      await tester.pumpWidget(admin.screen('GB'));
      expect(admin.calls, ['describe en-CA']);
      gate.complete();
      await tester.pumpAndSettle();
      expect(admin.calls, ['describe en-CA', 'describe en-GB', 'members']);
      expect(admin.loaded, [true]);
      expect(find.text('Title en-GB'), findsOneWidget);
      expect(find.text('Title en-CA'), findsNothing);
    },
  );

  testWidgets('a language change during a write never repeats the write', (
    tester,
  ) async {
    final admin = _Administration();
    final gate = admin.write = Completer<void>();
    await tester.pumpWidget(admin.screen('US'));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('plugin-row-actions-alice')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Mute en-US'));
    await tester.pumpAndSettle();
    expect(admin.calls.last, 'mute');
    await tester.pumpWidget(admin.screen('CA'));
    await tester.pumpWidget(admin.screen('GB'));
    expect(admin.calls, ['describe en-US', 'members', 'mute']);
    gate.complete();
    await tester.pumpAndSettle();
    expect(admin.calls, [
      'describe en-US',
      'members',
      'mute',
      'members',
      'describe en-GB',
    ]);
    expect(find.text('Title en-GB'), findsOneWidget);
  });

  testWidgets('revocation suppresses the waiting description and callback', (
    tester,
  ) async {
    final admin = _Administration();
    final gate = admin.describe = Completer<void>();
    await tester.pumpWidget(admin.screen('US'));
    await tester.pumpWidget(admin.screen('GB'));
    admin.current = false;
    gate.complete();
    await tester.pumpAndSettle();
    expect(admin.calls, ['describe en-US']);
    expect(admin.loaded, isEmpty);
    expect(find.byType(ChoiceChip), findsNothing);
  });

  testWidgets('a translated menu cannot reuse an open row action', (
    tester,
  ) async {
    final admin = _Administration();
    await tester.pumpWidget(admin.screen('US'));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('plugin-row-actions-alice')));
    await tester.pumpAndSettle();
    await tester.pumpWidget(admin.screen('GB'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Mute en-US'));
    await tester.pumpAndSettle();
    expect(admin.calls, ['describe en-US', 'members', 'describe en-GB']);
    expect(find.text('Title en-GB'), findsOneWidget);
  });

  testWidgets('confirming an obsolete localized prompt never submits a write', (
    tester,
  ) async {
    final admin = _Administration()..confirm = true;
    await tester.pumpWidget(admin.screen('US'));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('plugin-row-actions-alice')));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Mute en-US'));
    await tester.pumpAndSettle();
    await tester.pumpWidget(admin.screen('GB'));
    await tester.pumpAndSettle();
    expect(admin.calls, ['describe en-US', 'members']);
    await tester.tap(find.widgetWithText(FilledButton, 'Mute en-US'));
    await tester.pumpAndSettle();
    expect(admin.calls, ['describe en-US', 'members', 'describe en-GB']);
    expect(find.text('Title en-GB'), findsOneWidget);
  });

  testWidgets(
    'a translation cannot change a row operation on the retained page',
    (tester) async {
      final admin = _Administration();
      await tester.pumpWidget(admin.screen('US'));
      await tester.pumpAndSettle();
      admin.changeOperation = true;
      await tester.pumpWidget(admin.screen('GB'));
      await tester.pumpAndSettle();
      expect(find.text('Title en-GB'), findsNothing);
      final key = find.byKey(const ValueKey('plugin-row-actions-alice'));
      expect(tester.widget<PopupMenuButton>(key).enabled, isFalse);
      admin.changeOperation = false;
      await tester.tap(
        find.text(ClientStrings.resolve(const Locale('en')).retryManagement),
      );
      await tester.pumpAndSettle();
      expect(admin.calls, [
        'describe en-US',
        'members',
        'describe en-GB',
        'describe en-GB',
      ]);
      expect(tester.widget<PopupMenuButton>(key).enabled, isTrue);
      await tester.pump(const Duration(seconds: 5));
    },
  );
}
