import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:ekdys_client/updates/release_download.dart';
import 'package:ekdys_client/updates/verified_asset.dart';

import 'package:ekdys_client/build_info.dart';
import 'package:ekdys_client/updates/client_updates.dart';
import 'package:ekdys_client/navigation/navigation_badge.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/widgets/navigation/client_navigation.dart';
import 'package:ekdys_client/widgets/navigation/navigation_badge.dart';
import 'package:ekdys_client/widgets/navigation/navigation_entry.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:ekdys_client/widgets/settings/settings_panel.dart';
import 'package:ekdys_client/widgets/settings/version_panel.dart';
import 'package:flutter/rendering.dart' show RenderParagraph;
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';
import 'support/keyboard.dart';
import 'support/update_release.dart';
import 'support/widget_screenshots.dart';

Map<String, Object> release(
  String tag, {
  bool draft = false,
  bool prerelease = false,
}) => {
  'tag_name': tag,
  'draft': draft,
  'prerelease': prerelease,
  'html_url': 'https://attacker.invalid/ignored',
  'assets': <Object>[],
};

const cli = CliBuildInfo(
  version: '0.1.1',
  target: 'aarch64-apple-darwin',
  flavor: 'reference',
  sha256: {
    'ekdys-cli':
        '1111111111111111111111111111111111111111111111111111111111111111',
    'ekdys-worker':
        '2222222222222222222222222222222222222222222222222222222222222222',
  },
);
const info = ClientBuildInfo(
  version: '0.1.1',
  target: 'aarch64-apple-darwin',
  cli: cli,
);

void main() {
  if (screenshotDirectory.isNotEmpty) ScreenshotTestBinding();
  TestWidgetsFlutterBinding.ensureInitialized();

  test(
    'badge aggregation keeps count and attention and ignores cleared items',
    () {
      expect(
        NavigationBadge.combine([null, const NavigationBadge(count: 0)]),
        isNull,
      );
      final combined = NavigationBadge.combine([
        const NavigationBadge(count: 3),
        const NavigationBadge(),
        const NavigationBadge(count: 2),
      ])!;
      expect(combined.count, 5);
      expect(combined.attention, isTrue);
      expect(combined.countLabel(), '5');
      final statuses = NavigationBadge.combine([
        const NavigationBadge(updateAvailable: true),
        const NavigationBadge(count: 7, packageMismatch: true),
        const NavigationBadge(count: 2),
      ])!;
      expect(statuses.count, 9);
      expect(statuses.attention, isFalse);
      expect(statuses.primary(), NavigationBadgeType.mismatch);
      expect(statuses.updateAvailable, isTrue);
      expect(
        NavigationBadge.combine([const NavigationBadge(updateAvailable: true)])
            ?.primary(),
        NavigationBadgeType.update,
      );
      expect(
        const NavigationBadge(
          count: 1,
          updateAvailable: true,
          order: [
            NavigationBadgeType.update,
            NavigationBadgeType.count,
            NavigationBadgeType.mismatch,
          ],
        ).primary(),
        NavigationBadgeType.update,
      );
    },
  );

  test('badge labels keep short counts exact and support compact limits', () {
    expect(const NavigationBadge(count: 0).countLabel(), isNull);
    expect(const NavigationBadge(count: 998).countLabel(), '998');
    expect(const NavigationBadge(count: 999).countLabel(), '999');
    expect(const NavigationBadge(count: 1000).countLabel(), '999+');
    expect(
      const NavigationBadge(count: 999, attention: true).countLabel(),
      '999',
    );
    const compact = BadgeCountFormat.compact;
    expect(
      const NavigationBadge(count: 998).countLabel(format: compact),
      '998',
    );
    expect(
      const NavigationBadge(count: 1000).countLabel(format: compact),
      '1k',
    );
    expect(
      const NavigationBadge(count: 11000).countLabel(format: compact),
      '1.1w',
    );
    expect(
      const NavigationBadge(count: 1019)
          .countLabel(format: compact, maxCount: 1000),
      '1k+',
    );
    expect(
      const NavigationBadge(count: 999999)
          .countLabel(format: compact, maxCount: 10000),
      '1w+',
    );
    expect(
      const NavigationBadge(
        count: 999999999,
        attention: true,
      ).countLabel(format: compact),
      '999.9m',
    );
  });

  testWidgets('navigation renders one marker in plugin order', (tester) async {
    Future<void> show(NavigationBadge badge) => tester.pumpWidget(
      MaterialApp(
        home: Scaffold(body: NavigationBadgeLabel(badge: badge)),
      ),
    );
    final semantics = tester.ensureSemantics();
    try {
      await show(
        const NavigationBadge(
          count: 11,
          packageMismatch: true,
          updateAvailable: true,
        ),
      );
      expect(find.byIcon(Icons.priority_high_rounded), findsOneWidget);
      expect(find.byIcon(Icons.refresh_rounded), findsNothing);
      expect(find.text('11'), findsNothing);
      expect(
        find.bySemanticsLabel(RegExp('11 notifications.*Update available')),
        findsOneWidget,
      );
    } finally {
      semantics.dispose();
    }
    await show(const NavigationBadge(count: 11, updateAvailable: true));
    expect(find.text('11'), findsOneWidget);
    expect(find.byIcon(Icons.refresh_rounded), findsNothing);
    await show(const NavigationBadge(updateAvailable: true));
    expect(find.byIcon(Icons.refresh_rounded), findsOneWidget);
  });

  test('badge themes allow bounded display changes only', () {
    final config = ThemeDocument.read({
      'name': 'Badges',
      'badges': {
        'visible': false,
        'showCount': false,
        'maxCount': 99,
        'countFormat': 'compact',
        'maxWidth': 30,
        'dotSize': 8,
        'background': '#1188aa',
        'fontSize': 12,
        'size': 20,
      },
    });
    final appearance = config.resolve(Brightness.light);
    expect(appearance.badges.visible, isFalse);
    expect(appearance.badges.countFormat, BadgeCountFormat.compact);
    expect(appearance.badges.maxWidth, 30);
    expect(appearance.badges.dotSize, 8);
    expect(ThemeDocument.read(config.toJson()).toJson(), config.toJson());
    for (final invalid in [
      {'visible': 'false'},
      {'count': 10},
      {'permission': true},
      {'size': 1000},
      {'fontSize': 0},
      {'offsetX': 100},
      {'maxCount': 1},
      {'maxWidth': 1000},
      {'dotSize': 0},
      {'countFormat': 'custom'},
      {'icon': 'arbitrary'},
      {'iconSize': 40},
    ]) {
      expect(
        () => ThemeDocument.read({'name': 'Bad', 'badges': invalid}),
        throwsFormatException,
      );
    }
  });

  test('plugin badge preference preserves state on failed storage', () async {
    var fail = false;
    final preferences = PresentationPreferences(
      persist: (_, _) async {
        if (fail) throw StateError('disk_full');
      },
    );
    addTearDown(preferences.dispose);
    await preferences.hideBadge('dev.ekdys.test', true);
    expect(preferences.hidesBadge('dev.ekdys.test'), isTrue);
    fail = true;
    await expectLater(
      preferences.hideBadge('dev.ekdys.test', false),
      throwsStateError,
    );
    expect(preferences.hidesBadge('dev.ekdys.test'), isTrue);
    expect(preferences.busy, isFalse);
  });

  testWidgets(
    'hidden built-in badges merge into avatar and stay per menu item',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      Widget page(double width) {
        tester.view.physicalSize = Size(width, 600);
        return MaterialApp(
          home: Scaffold(
            bottomNavigationBar: ClientNavigation(
              strings: ClientStrings.resolve(const Locale('en')),
              horizontal: true,
              onAccountAction: () {},
              pluginEntries: [
                NavigationItem(
                  id: 'chat',
                  label: 'Chat',
                  badge: const NavigationBadge(count: 1000),
                  onPressed: () {},
                ),
              ],
              builtInEntries: [
                NavigationItem(
                  id: 'plugins',
                  label: 'Plugins',
                  badge: const NavigationBadge(count: 3),
                  onPressed: () {},
                ),
                NavigationItem(
                  id: 'settings',
                  label: 'Settings',
                  badge: const NavigationBadge(),
                  onPressed: () {},
                ),
              ],
            ),
          ),
        );
      }

      await tester.pumpWidget(page(200));
      await tester.pumpAndSettle();
      final avatar = find.byKey(const ValueKey('account-entry'));
      expect(
        find.descendant(of: avatar, matching: find.text('3')),
        findsOneWidget,
      );
      expect(find.text('999+'), findsOneWidget);
      await tester.tap(avatar);
      await tester.pumpAndSettle();
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('account-plugins')),
          matching: find.text('3'),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('account-settings')),
          matching: find.byType(NavigationBadgeLabel),
        ),
        findsOneWidget,
      );
      await tester.tap(avatar);
      await tester.pumpAndSettle();
      await tester.pumpWidget(page(390));
      await tester.pumpAndSettle();
      expect(
        find.descendant(
          of: avatar,
          matching: find.byType(NavigationBadgeLabel),
        ),
        findsNothing,
      );
      Size badgeSize(String id) => tester.getSize(
        find.descendant(
          of: find.byKey(ValueKey('navigation-$id')),
          matching: find.byType(NavigationBadgeLabel),
        ),
      );
      final single = badgeSize('plugins');
      final capped = badgeSize('chat');
      expect(single.height, 16);
      expect(single.width, lessThan(26));
      expect(capped.height, single.height);
      expect(capped.width, greaterThan(single.width));
      expect(capped.width, lessThanOrEqualTo(40));
      expect(badgeSize('settings'), const Size.square(7));
      final settings = tester.renderObject<RenderParagraph>(
        find.text('Settings'),
      );
      expect(settings.constraints.maxWidth, 56);
      expect(settings.text.style?.fontSize, 11);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'counts, dots and icons share theme rules and keep badge meaning',
    (tester) async {
      Future<void> show(
        NavigationBadge badge,
        Map<String, Object?> fields,
      ) async {
        await tester.pumpWidget(
          MaterialApp(
            theme: clientTheme(
              Brightness.light,
              ThemeDocument.read({'name': 'Badge style', 'badges': fields}),
            ),
            home: Scaffold(
              body: Center(child: NavigationBadgeLabel(badge: badge)),
            ),
          ),
        );
        await tester.pumpAndSettle();
      }

      const count = NavigationBadge(count: 42);
      final box = find.byType(NavigationBadgeLabel);
      await show(count, {'icon': 'restart'});
      expect(find.text('42'), findsOneWidget);
      expect(find.byIcon(Icons.restart_alt_rounded), findsNothing);
      await show(count, {'showCount': false});
      expect(find.text('42'), findsNothing);
      expect(tester.getSize(box), const Size.square(7));
      await show(count, {
        'showCount': false,
        'icon': 'restart',
        'size': 12,
        'iconSize': 16,
      });
      final restart = find.byIcon(Icons.restart_alt_rounded);
      expect(tester.getSize(box), const Size.square(12));
      expect(tester.getSize(restart), const Size.square(8));
      expect(tester.getCenter(restart), tester.getCenter(box));
      expect(find.bySemanticsLabel('42 notifications'), findsOneWidget);
      const refresh = NavigationBadge(glyph: BadgeGlyph.refresh);
      expect(NavigationBadge.combine([refresh])?.glyph, BadgeGlyph.refresh);
      expect(NavigationBadge.combine([refresh, count])?.glyph, isNull);
      await show(refresh, {});
      expect(find.byIcon(Icons.refresh_rounded), findsOneWidget);
      await show(refresh, {'icon': 'dot'});
      expect(tester.getSize(box), const Size.square(7));
      await show(refresh, {'visible': false});
      expect(find.byIcon(Icons.refresh_rounded), findsNothing);
      expect(tester.getSize(box), Size.zero);
    },
  );

  test(
    'release metadata ignores native tags and selects newest stable client',
    () {
      final value = parseClientReleases(
        jsonEncode([
          release('build-99-aarch64-apple-darwin'),
          release('v9.0.0', draft: true),
          release('v8.0.0', prerelease: true),
          release('v0.2.0'),
          release('v0.10.0'),
        ]),
      )!;
      expect(value.version, '0.10.0');
      expect(() => parseClientReleases('{}'), throwsFormatException);
      expect(
        () =>
            parseClientReleases(jsonEncode(List.filled(21, release('v0.2.0')))),
        throwsFormatException,
      );
    },
  );

  test(
    'tagged preview builds can update to another preview or the stable release',
    () async {
      final bundle = {
        'name': 'ekdys-0.1.1-macos-arm64.dmg',
        'id': 42,
        'size': 200,
        'state': 'uploaded',
        'digest': 'sha256:${'4' * 64}',
      };
      final preview = {
        ...release('v0.1.1-preview.2', prerelease: true),
        'assets': [
          {...bundle, 'name': 'ekdys-0.1.1-preview.2-macos-arm64.dmg'},
        ],
      };
      final stable = {
        ...release('v0.1.1'),
        'assets': [bundle],
      };
      var source = jsonEncode([preview]);
      final windows = {
        ...preview,
        'assets': [
          {
            ...bundle,
            'name': 'ekdys-0.1.1-preview.2-windows-x64-preview-setup.exe',
          },
        ],
      };
      expect(
        parseClientReleases(
          jsonEncode([windows]),
          includePreview: true,
          target: 'x86_64-pc-windows-msvc',
        )?.asset?.name,
        'ekdys-0.1.1-preview.2-windows-x64-preview-setup.exe',
      );
      final stableWindows = {
        ...stable,
        'assets': [
          {...bundle, 'name': 'ekdys-0.1.1-windows-x64-preview.zip'},
          {
            ...bundle,
            'id': 43,
            'name': 'ekdys-0.1.1-windows-x64-preview-setup.exe',
          },
        ],
      };
      final windowsAsset = parseClientReleases(
        jsonEncode([stableWindows]),
        target: 'x86_64-pc-windows-msvc',
      )?.asset;
      expect(windowsAsset?.id, 43);
      expect(windowsAsset?.requiresManualLaunch, isTrue);
      final updates = fixtureClientUpdates(fetch: () async => source);
      addTearDown(updates.dispose);
      const installed = ClientBuildInfo(
        version: '0.1.1',
        target: 'aarch64-apple-darwin',
        cli: cli,
        preview: 1,
      );
      await updates.check(info);
      expect(updates.status, UpdateStatus.unavailable);
      await updates.check(installed);
      expect(updates.release?.displayVersion, '0.1.1-preview.2');
      expect(
        updates.release?.asset?.name,
        'ekdys-0.1.1-preview.2-macos-arm64.dmg',
      );
      source = jsonEncode([preview, stable]);
      await updates.check(installed);
      expect(updates.release?.displayVersion, '0.1.1');
    },
  );

  test(
    'Linux updates discover the published preview archive through the manifest',
    () async {
      const target = 'x86_64-unknown-linux-gnu';
      const preview = 'ekdys-0.2.0-linux-x64-preview.tar.gz';
      const signed = 'ekdys-0.2.0-linux-x64.tar.gz';
      final bundle = {
        'id': 42,
        'size': 200,
        'state': 'uploaded',
        'digest': 'sha256:${'4' * 64}',
      };
      final candidate = {
        ...release('v0.2.0'),
        'assets': [
          {...bundle, 'name': preview},
        ],
      };
      final updates = fixtureClientUpdates(
        fetch: () async => jsonEncode([candidate]),
      );
      addTearDown(updates.dispose);
      await updates.check(
        const ClientBuildInfo(version: '0.1.1', target: target),
      );
      expect(updates.status, UpdateStatus.available);
      expect(updates.release?.asset?.name, preview);

      candidate['assets'] = [
        {...bundle, 'name': preview},
        {...bundle, 'name': signed, 'id': 43},
      ];
      await updates.check(
        const ClientBuildInfo(version: '0.1.1', target: target),
      );
      expect(updates.release?.asset?.name, signed);
    },
  );

  test('checks keep bounded states, reject overlap and preserve available hint on failure', () async {
    var source = jsonEncode([release('v0.2.0')]);
    var fail = false;
    final updates = fixtureClientUpdates(
      fetch: () async {
        if (fail) throw StateError('offline');
        return source;
      },
    );
    addTearDown(updates.dispose);
    await updates.check(info);
    expect(updates.status, UpdateStatus.available);
    fail = true;
    await updates.check(info);
    expect(updates.status, UpdateStatus.failed);
    expect(updates.release!.version, '0.2.0');
    fail = false;
    source = jsonEncode([release('v0.1.1')]);
    await updates.check(info);
    expect(updates.status, UpdateStatus.current);
    expect(updates.release, isNull);
    source = '[]';
    await updates.check(info);
    expect(updates.status, UpdateStatus.unavailable);
    final pending = Completer<String>();
    var calls = 0;
    final blocked = ClientUpdates(
      fetch: () {
        calls++;
        return pending.future;
      },
    );
    final first = blocked.check(info);
    await blocked.check(info);
    expect(calls, 1);
    blocked.dispose();
    pending.complete('[]');
    await first;
  });

  test('updates require latest.json and its matching package digest', () async {
    final source = jsonEncode([
      {
        ...release('v0.2.0'),
        'assets': [
          {
            'name': 'ekdys-0.2.0-macos-arm64.dmg',
            'id': 42,
            'size': 100,
            'state': 'uploaded',
            'digest': 'sha256:${'4' * 64}',
          },
        ],
      },
    ]);
    final missing = ClientUpdates(fetch: () async => source);
    final mismatch = fixtureClientUpdates(
      fetch: () async => source,
      editManifest: (manifest) => manifest.replaceFirst('4' * 64, '5' * 64),
    );
    for (final updates in [missing, mismatch]) {
      addTearDown(updates.dispose);
      await updates.check(info);
      expect(updates.status, UpdateStatus.failed);
      expect(updates.release, isNull);
    }
  });

  testWidgets(
    'update actions show labels when a narrow settings row fits them',
    (tester) async {
      final updates = ClientUpdates(fetch: () async => '[]');
      addTearDown(updates.dispose);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(360, 640);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final strings = ClientStrings.resolve(const Locale('zh'));
      await tester.pumpWidget(
        MaterialApp(
          theme: clientTheme(Brightness.dark),
          home: Scaffold(
            body: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 36),
              child: VersionPanel(
                strings: strings,
                info: Future.value(info),
                updates: updates,
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final control = find.byKey(const ValueKey('check-updates'));
      final button = find.descendant(
        of: control,
        matching: find.byType(OutlinedButton),
      );
      expect(
        find.descendant(of: button, matching: find.text('检查更新')),
        findsOneWidget,
      );
      expect(tester.getRect(button).right, 324);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('only a newer downloadable release opens the update dialog', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(360, 640);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    const notes =
        '优化移动端的启动画面，石巢标志在启动时短暂展开。\n'
        '更新窗口并列显示当前版本与可用版本，下载进度集中展示。';
    Map<String, Object> withBundle(String version, {String body = notes}) => {
      ...release('v$version'),
      'body': body,
      'assets': [
        for (final (index, name) in [
          'Ekdys-macos-arm64.dmg',
          'Ekdys-$version-macos-arm64.dmg',
          'ekdys-$version-macos-arm64.dmg',
        ].indexed)
          {
            'name': name,
            'id': index + 1,
            'size': 25 * 1024 * 1024,
            'state': 'uploaded',
            'digest': 'sha256:${'4' * 64}',
          },
      ],
    };
    var source = jsonEncode([withBundle('0.2.0')]);
    final updates = fixtureClientUpdates(fetch: () async => source);
    addTearDown(updates.dispose);
    final preferences = PresentationPreferences();
    addTearDown(preferences.dispose);
    final themes = ThemeLibrary();
    addTearDown(themes.dispose);
    final strings = ClientStrings.resolve(const Locale('zh'));
    final screenshot = GlobalKey();
    final buildInfo = Future.value(info);
    final config = ThemeDocument.read({
      'name': 'Preview',
      'fontFamily': screenshotDirectory.isNotEmpty ? 'Preview' : null,
    });
    await loadScreenshotFonts(tester);
    await tester.pumpWidget(
      MaterialApp(
        theme: clientTheme(Brightness.light, config),
        darkTheme: clientTheme(Brightness.dark, config),
        builder: (context, child) =>
            RepaintBoundary(key: screenshot, child: child!),
        home: Scaffold(
          body: Column(
            children: [
              PageHeader(
                page: ClientPage.settings,
                strings: strings,
                padding: const EdgeInsets.all(16),
                onOpen: (_) {},
              ),
              Expanded(
                child: SettingsPanel(
                  strings: strings,
                  preferences: preferences,
                  theme: ThemeMode.system,
                  themes: themes,
                  buildInfo: buildInfo,
                  updates: updates,
                ),
              ),
            ],
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final check = find.byKey(const ValueKey('check-updates'));
    await tester.ensureVisible(check);
    await tester.tap(check);
    await tester.pumpAndSettle();
    final dialog = find.byType(AlertDialog);
    expect(dialog, findsOneWidget);
    expect(
      find.descendant(of: dialog, matching: find.text('更新说明')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: dialog, matching: find.text(notes)),
      findsOneWidget,
    );
    expect(
      find.descendant(of: dialog, matching: find.text('v0.1.1')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: dialog, matching: find.text('v0.2.0')),
      findsOneWidget,
    );
    await captureWidgetScreenshot(tester, screenshot, 'update-mobile-light');
    if (screenshotDirectory.isNotEmpty) {
      tester.view.physicalSize = const Size(960, 620);
      tester.platformDispatcher.platformBrightnessTestValue = Brightness.dark;
      addTearDown(tester.platformDispatcher.clearPlatformBrightnessTestValue);
      await tester.pumpAndSettle();
      await captureWidgetScreenshot(tester, screenshot, 'update-desktop-dark');
      tester.view.physicalSize = const Size(360, 640);
      tester.platformDispatcher.clearPlatformBrightnessTestValue();
      await tester.pumpAndSettle();
    }
    expect(
      find.descendant(of: dialog, matching: find.text(strings.prepareUpdate)),
      findsOneWidget,
    );
    expect(updates.release?.asset?.id, 3);
    expect(updates.hasUpdate, isTrue);
    await tester.tap(
      find.descendant(of: dialog, matching: find.text(strings.cancel)),
    );
    await tester.pumpAndSettle();
    expect(dialog, findsNothing);
    expect(find.text(strings.prepareUpdate), findsNothing);

    tester.view.physicalSize = const Size(320, 420);
    tester.platformDispatcher.textScaleFactorTestValue = 1.4;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    const endOfNotes = '更新说明结束。';
    source = jsonEncode([
      withBundle('0.2.0', body: '${'$notes\n\n' * 8}$endOfNotes'),
    ]);
    await tester.pumpAndSettle();
    await tester.ensureVisible(check);
    await tester.tap(check);
    await tester.pumpAndSettle();
    final scroll = find.descendant(
      of: dialog,
      matching: find.byType(Scrollable),
    );
    final download = find.descendant(
      of: dialog,
      matching: find.text(strings.prepareUpdate),
    );
    final actionPosition = tester.getCenter(download);
    await tester.drag(scroll, const Offset(0, -180));
    await tester.pumpAndSettle();
    expect(
      tester.state<ScrollableState>(scroll).position.pixels,
      greaterThan(0),
    );
    expect(tester.getCenter(download), actionPosition);
    await tester.tap(
      find.descendant(of: dialog, matching: find.text(strings.cancel)),
    );
    await tester.pumpAndSettle();

    await tester.ensureVisible(check);
    source = jsonEncode([withBundle('0.1.1')]);
    await tester.tap(check);
    await tester.pumpAndSettle();
    expect(dialog, findsNothing);
    expect(updates.status, UpdateStatus.current);
    expect(updates.hasUpdate, isFalse);
    expect(updates.release, isNull);
    expect(find.text('下载当前版本'), findsNothing);

    source = jsonEncode([withBundle('0.1.0')]);
    await tester.tap(check);
    await tester.pumpAndSettle();
    expect(updates.release, isNull);
    expect(find.byType(AlertDialog), findsNothing);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'bundled CLI only displays its version and client updates require matching assets',
    (tester) async {
      final updates = fixtureClientUpdates(
        fetch: () async =>
            jsonEncode([release('v0.2.0'), release('server-v9.0.0')]),
      );
      addTearDown(updates.dispose);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(280, 580);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      await tester.pumpWidget(
        MaterialApp(
          builder: (context, child) => MediaQuery.withClampedTextScaling(
            minScaleFactor: 1.5,
            maxScaleFactor: 1.5,
            child: child!,
          ),
          home: Scaffold(
            body: VersionPanel(
              strings: ClientStrings.resolve(const Locale('en')),
              info: Future.value(info),
              updates: updates,
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final client = find.byKey(const ValueKey('client-version'));
      final button = find.byKey(const ValueKey('check-updates'));
      final cliLabel = find.byKey(const ValueKey('cli-version'));
      for (final (row, label, key) in [
        (client, 'Client', 'client-version-value'),
        (cliLabel, 'ekdys-cli', 'cli-version-value'),
      ]) {
        final name = find.descendant(of: row, matching: find.text(label));
        final value = find.descendant(
          of: row,
          matching: find.byKey(ValueKey(key)),
        );
        expect(name, findsOneWidget);
        expect(tester.widget<Text>(value).data, 'v0.1.1');
        expect(
          tester.getCenter(value).dy,
          greaterThan(tester.getCenter(name).dy),
        );
      }
      expect(find.byTooltip('Client · Check updates'), findsOneWidget);
      expect(find.byTooltip('ekdys-cli · Check updates'), findsNothing);
      expect(find.byKey(const ValueKey('check-cli-updates')), findsNothing);
      final bundled = find.text('Bundled component');
      expect(bundled, findsOneWidget);
      expect(
        tester.getCenter(bundled).dy,
        closeTo(tester.getCenter(cliLabel).dy, 1),
      );
      expect(tester.getRect(bundled).right, tester.getRect(button).right);
      expect(find.text('Versions & updates'), findsNothing);
      expect(
        tester.getCenter(button).dy,
        closeTo(tester.getCenter(client).dy, 1),
      );
      expect(
        tester.getCenter(button).dx,
        greaterThan(tester.getCenter(client).dx),
      );
      final panel = find.byType(VersionPanel);
      final height = tester.getSize(panel).height;
      await tester.tap(button);
      await tester.pumpAndSettle();
      expect(tester.getSize(panel).height, height);
      expect(find.byType(AlertDialog), findsNothing);
      expect(
        find.text(
          'Update available: v0.2.0 · This release has no verified download metadata for this platform.',
        ),
        findsOneWidget,
      );
      expect(tester.takeException(), isNull);
    },
  );
  test(
    'download verifies digest and full size and removes incomplete candidates',
    () async {
      final base = Directory('../../.cache/client-checks/download-tests');
      await base.create(recursive: true);
      final directory = await base.createTemp('stream-');
      addTearDown(() => directory.delete(recursive: true));
      final bytes = utf8.encode('synthetic update file');
      final asset = ReleaseAsset(
        id: 1,
        name: 'Ekdys-macos-arm64.dmg',
        bytes: bytes.length,
        sha256: sha256.convert(bytes).toString(),
      );
      final candidate = File('${directory.path}/candidate');
      final received = <int>[];
      await writeVerifiedAsset(
        Stream.fromIterable([bytes.sublist(0, 4), bytes.sublist(4)]),
        candidate,
        asset,
        received.add,
      );
      expect(await candidate.readAsBytes(), bytes);
      expect(received, [4, bytes.length]);
      await expectLater(
        writeVerifiedAsset(
          Stream.value([0]),
          candidate,
          asset,
          (_) => fail('existing candidates must not receive progress'),
        ),
        throwsA(isA<FileSystemException>()),
      );
      expect(await candidate.readAsBytes(), bytes);
      await candidate.delete();
      for (final chunks in [
        [bytes.sublist(0, bytes.length - 1)],
        [
          bytes,
          [1],
        ],
        [List.filled(bytes.length, 0)],
      ]) {
        await expectLater(
          writeVerifiedAsset(
            Stream.fromIterable(chunks),
            candidate,
            asset,
            (_) {},
          ),
          throwsFormatException,
        );
        expect(await candidate.exists(), isFalse);
      }
      await expectLater(
        writeVerifiedAsset(
          Stream<List<int>>.error(StateError('cancelled')),
          candidate,
          asset,
          (_) {},
        ),
        throwsStateError,
      );
      expect(await candidate.exists(), isFalse);
      expect(
        githubAssetRedirect(
          'https://release-assets.githubusercontent.com/a?token=x',
        ).host,
        'release-assets.githubusercontent.com',
      );
      for (final uri in [
        'http://release-assets.githubusercontent.com/a',
        'https://release-assets.githubusercontent.com.evil/a',
        'https://user@release-assets.githubusercontent.com/a',
        'https://release-assets.githubusercontent.com:443/a',
        'https://release-assets.githubusercontent.com/a#x',
      ]) {
        expect(() => githubAssetRedirect(uri), throwsFormatException);
      }
    },
  );

  test(
    'release assets require exact platform, bound size and GitHub digest',
    () {
      final raw = release('v0.2.0');
      final asset = <String, Object>{
        'name': 'ekdys-0.2.0-macos-arm64.dmg',
        'id': 1,
        'size': 100,
        'state': 'uploaded',
        'digest': 'sha256:${'a' * 64}',
      };
      raw['assets'] = [
        {...asset, 'name': 'Ekdys-macos-arm64.dmg'},
        {...asset, 'name': 'Ekdys-0.2.0-macos-arm64.dmg'},
      ];
      expect(
        parseClientReleases(jsonEncode([raw]), target: info.target)!.asset,
        isNull,
      );
      raw['assets'] = [asset];
      final parsed = parseClientReleases(
        jsonEncode([raw]),
        target: info.target,
      )!;
      expect(parsed.asset!.name, 'ekdys-0.2.0-macos-arm64.dmg');
      expect(
        parseClientReleases(
          jsonEncode([raw]),
          target: 'aarch64-linux-android',
        )!.asset,
        isNull,
      );
      const linux = 'ekdys-0.2.0-linux-x64.tar.gz';
      raw['assets'] = [
        asset,
        {...asset, 'id': 2, 'name': linux},
      ];
      expect(
        parseClientReleases(
          jsonEncode([raw]),
          target: 'x86_64-unknown-linux-gnu',
        )!.asset?.name,
        linux,
      );
      for (final patch in [
        <String, Object>{'size': maxClientDownloadBytes + 1},
        {'digest': 'sha256:bad'},
        {'id': 0},
        {'state': 'new'},
      ]) {
        raw['assets'] = [
          {...asset, ...patch},
        ];
        expect(
          () => parseClientReleases(jsonEncode([raw]), target: info.target),
          throwsFormatException,
        );
      }
      raw['assets'] = [asset, asset];
      expect(
        () => parseClientReleases(jsonEncode([raw]), target: info.target),
        throwsFormatException,
      );
    },
  );
}
