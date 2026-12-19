import 'dart:convert';
import 'dart:io';

import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/plugin_view.dart';
import 'package:ekdys_client/l10n/locale.dart';
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/workspace/plugin_dialog.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test(
    'language validation and lookup agree with plugin and core fixtures',
    () {
      final cases = jsonDecode(
        File('../../tests/fixtures/locales.json').readAsStringSync(),
      ) as Map;
      for (final tag in cases['valid'] as List) {
        expect(isLocaleTag(tag), isTrue, reason: tag);
      }
      for (final tag in cases['invalid'] as List) {
        expect(isLocaleTag(tag), isFalse, reason: tag);
      }
      for (final row in cases['matches'] as List) {
        final tags = (row[1] as List).cast<String>();
        final table = {for (final tag in tags) tag: tag};
        expect(matchLocale(row[0], table), row[2], reason: row.toString());
      }
    },
  );

  test('unsupported locales retain explicit withdrawal captions only', () {
    final view = PluginView.parse({
      'revision': 1,
      'view': {
        'text': '',
        'actions': [],
        'localizations': {
          'en': {
            'labels': {'item.m1.sender': 'Deleted account'},
          },
          'zh': {
            'labels': {'item.m1.sender': '已注销账号'},
          },
        },
      },
    });
    const removed = PluginListItem(
      'm1',
      null,
      side: PluginMessageSide.incoming,
      sender: 'Deleted account',
    );
    const ordinary = PluginListItem(
      'm2',
      null,
      side: PluginMessageSide.incoming,
      sender: 'Private name',
    );
    expect(
      view.senderCaption(removed, view.localized('zh-Hans')?.labels),
      '已注销账号',
    );
    expect(
      view.senderCaption(removed, view.localized('es')?.labels),
      'Deleted account',
    );
    expect(view.senderCaption(ordinary, view.localized('es')?.labels), isNull);
  });

  test('the first supported preference retains its full tag for plugins', () {
    final strings = ClientStrings.preferred(const [
      Locale('xx'),
      Locale.fromSubtags(
        languageCode: 'zh',
        scriptCode: 'Hant',
        countryCode: 'TW',
      ),
      Locale('en'),
    ]);
    expect(strings.settings, '设置');
    expect(strings.localeTag, 'zh-Hant-TW');
    expect(ClientStrings.preferred([]).settings, 'Settings');
    expect(ClientStrings.resolve(const Locale('xx')).settings, 'Settings');
    final view = PluginView.parse({
      'revision': 1,
      'view': {
        'text': 'Inbox',
        'trayLabel': 'Inbox',
        'actions': [],
        'localizations': {
          for (final tag in [
            'en',
            'zh',
            'es-419',
            'zh-TW',
            'zh-Hant',
            'zh-Hans',
          ])
            tag: {'trayLabel': tag},
        },
      },
    });
    expect(view.localizedTrayLabel(strings.localeTag), 'zh-Hant');
    expect(view.localizedTrayLabel('zh-CN'), 'zh');
    expect(view.localizedTrayLabel('pt-BR'), 'Inbox');
    expect(view.localizedTrayLabel('es-419'), 'es-419');
  });

  test(
    'typed messages interpolate once and preserve native template tokens',
    () {
      for (final language in clientLanguages) {
        final strings = ClientStrings(language);
        const name = r"{$name} $& {tag} \' <input>";
        expect(strings.sendAttachmentsTo(name), contains(name));
        expect(strings.registrationMailCodeHint, contains('{{code}}'));
        expect(strings.accountEmailLabels['codeExpires'], contains('{time}'));
        expect(strings.reviewLines(1, 1), isNot(contains('2')));
        expect(strings.reviewLines(1, 2), contains('2'));
        expect(
          strings.pluginUpdateVersionLabel(version: '{tag}', tag: name),
          contains('{tag}'),
        );
        expect(strings.serverLogResult(''), '');
      }
    },
  );

  test('saving is exclusive even when persistence reenters, failure preserves the selection', () async {
    final writes = <Object>[];
    late final PresentationPreferences settings;
    final english = ClientStrings.resolve(const Locale('en')).selectedLanguage;
    final chinese = ClientStrings.resolve(const Locale('zh')).selectedLanguage;
    settings = PresentationPreferences(
      persist: (key, value) async {
        writes.add(value);
        if (value == 'en') await settings.selectLanguage(chinese);
        if (value == 'zh') throw StateError('disk_full');
      },
    );
    addTearDown(settings.dispose);
    await settings.selectLanguage(english);
    expect(writes, ['en']);
    await expectLater(settings.selectLanguage(chinese), throwsStateError);
    expect(settings.language, english);
    await settings.selectLanguage(null);
    expect(settings.language, isNull);
    expect(writes, ['en', 'zh', 'system']);
    expect(settings.busy, isFalse);
  });

  testWidgets(
    'system changes update the shell until an explicit language is saved',
    (tester) async {
      final settings = PresentationPreferences();
      addTearDown(settings.dispose);
      final dispatcher = tester.platformDispatcher;
      addTearDown(dispatcher.clearLocalesTestValue);
      dispatcher.localesTestValue = const [Locale('xx'), Locale('zh')];
      await tester.pumpWidget(
        EkdysClient(bridge: ClientBridge(), preferences: settings),
      );
      await tester.pumpAndSettle();
      Locale? locale() =>
          tester.widget<MaterialApp>(find.byType(MaterialApp).first).locale;
      expect(locale(), const Locale('zh'));
      dispatcher.localesTestValue = const [Locale('en', 'US')];
      await tester.pumpAndSettle();
      expect(locale(), const Locale('en'));
      await settings.selectLanguage(
        ClientStrings.resolve(const Locale('zh')).selectedLanguage,
      );
      await tester.pumpAndSettle();
      dispatcher.localesTestValue = const [Locale('en', 'GB')];
      await tester.pumpAndSettle();
      expect(locale(), const Locale('zh'));
      await settings.selectLanguage(null);
      await tester.pumpAndSettle();
      expect(locale(), const Locale('en'));
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpAndSettle();
    },
  );

  testWidgets(
    'picker keeps ordered localized selections and paging during filtering',
    (tester) async {
      final actions = <String>[];
      Future<void> show({bool more = true}) async {
        final view = PluginView.parse({
          'revision': more ? 1 : 2,
          'view': {
            'text': '',
            'actions': [
              {'id': 'close', 'label': 'Close'},
              if (more) {'id': 'more', 'label': 'More'},
            ],
            'dialog': {
              'title': 'Choose',
              'closeAction': 'close',
              'submitLabel': 'Done',
              'blocked': false,
              'picker': {
                'filterLabel': 'Filter',
                'selectionLabel': 'Selection',
                'selected': ['b', 'a'],
              },
            },
            'input': {'id': 'name', 'label': 'Name', 'maxBytes': 80},
            'navigation': {
              'id': 'pick',
              'label': 'Candidates',
              'emptyText': 'No matches',
              'selected': null,
              'items': [
                {'id': 'a', 'label': 'One'},
                {'id': 'b', 'label': 'Two'},
                if (!more) {'id': 'c', 'label': 'Other'},
              ],
            },
            'localizations': {
              'zh': {
                'labels': {
                  'entry.a': '甲',
                  'entry.b': '乙',
                  if (more) 'action.more': '更多',
                },
              },
            },
          },
        });
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: PluginDialogPanel(
                view: view,
                localization: view.localized('zh-Hant-TW'),
                busy: false,
                closeLabel: 'Close',
                splitWidth: 520,
                onClose: () {},
                onSelect: actions.add,
                onAction: (action) => actions.add(action.id),
                onSubmit: (_) async => true,
                onSetting: (_, _) {},
                onEntryAction: (_, _) {},
                accountAvatar: (_) => null,
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
      }

      await show();
      expect(find.byIcon(Icons.check), findsNWidgets(2));
      final filter = find.byKey(const ValueKey('plugin-dialog-filter'));
      final input = find.byKey(const ValueKey('plugin-dialog-input'));
      await tester.enterText(input, 'My group');
      await tester.enterText(filter, 'other');
      await tester.pumpAndSettle();
      expect(find.text('No matches'), findsOneWidget);
      expect(
        tester.getTopLeft(find.text('乙')).dy,
        lessThan(tester.getTopLeft(find.text('甲')).dy),
      );
      await tester.tap(find.text('更多'));
      await show(more: false);
      expect(find.text('更多'), findsNothing);
      expect(find.text('Other'), findsOneWidget);
      expect(tester.widget<TextField>(input).controller!.text, 'My group');
      expect(tester.widget<TextField>(filter).controller!.text, 'other');
      await tester.tap(find.byKey(const ValueKey('plugin-dialog-entry-c')));
      expect(actions, ['more', 'c']);
    },
  );
}
