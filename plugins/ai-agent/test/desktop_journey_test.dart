import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/https_request.dart';
import 'package:ekdys_client/bridge/plugin_view.dart';
import 'package:ekdys_client/platform/request_transport.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/widgets/review/excerpt_picker.dart';
import 'package:ekdys_client/widgets/workspace/plugin_workspace.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../../../apps/ekdys-client/test/support/client_theme.dart';

class _PreviewBridge extends ClientBridge {
  Completer<bool>? _submission;
  int stops = 0;
  final routes = <(PluginView, String), PluginView>{};
  final searches = <(PluginView, String), PluginView>{};
  final destinations = <PluginView, ExcerptDestination>{};

  @override
  ExcerptDestination? get excerptRecipient => destinations[view];

  @override
  Future<void> dispatch(PluginAction action, {PluginView? observedView}) async {
    final current = view;
    if (current == null || !identical(current, observedView)) return;
    if (routes[(current, action.id)] case final next?) {
      view = next;
      notifyListeners();
    }
  }

  @override
  bool get busy => _submission != null;

  @override
  Future<bool> submit(
    PluginView observedView,
    String value, {
    PluginQuoteSelection? quote,
    LocalExcerpt? excerpt,
  }) async {
    if (searches[(observedView, value)] case final next?
        when identical(view, observedView)) {
      expect(excerpt, isNull);
      view = next;
      notifyListeners();
      return true;
    }
    final submission = _submission = Completer<bool>();
    try {
      return await submission.future;
    } finally {
      _submission = null;
    }
  }

  @override
  void cancelHttpsRequest() {
    stops++;
    _submission?.complete(false);
  }
}

class _JourneyConnection extends CliConnection {
  _JourneyConnection({required super.pluginDirectory});

  String? fixture;
  int launches = 0;

  @override
  RequestLauncher? get requestLauncher {
    final launch = super.requestLauncher;
    if (launch == null) return null;
    return (current, disconnected) {
      launches++;
      final path = fixture;
      if (path == null) return launch(current, disconnected);
      return openRequestTransport(
        path,
        verify: false,
        current: current,
        disconnected: disconnected,
      );
    };
  }
}

class _ScreenshotBinding extends AutomatedTestWidgetsFlutterBinding {
  @override
  bool get disableShadows => false;
}

const question = "怎样让插件在宽屏和窄屏之间切换布局？";
const answer =
    "按工作区的可用宽度切换布局。这样桌面窗口缩窄时，也能使用和手机相同的单栏视图。\n\n```dart\nfinal width = constraints.maxWidth;\nreturn width < 640\n    ? CompactView()\n    : SplitView();\n```\n\n把当前会话和输入草稿保存在布局组件之外，切换时就能接着编辑。";
const changeQuestion = '把窄屏阈值改成 640，再把间距从 8 改成 12。';
const stopQuestion = '等待停止的测试问题';
const bindingQuestion = '核对身份验证绑定';
const demoModel = 'demo-chat';
const secondModel = 'provider-returned-model';
const modelQuery = 'RETURNED';
const unmatchedQuery = 'missing-model';
const demoGateway = 'https://127.0.0.1/v1';
const demoInference = '$demoGateway/chat/completions';
const geminiModels = 'https://generativelanguage.googleapis.com/v1beta/models';
const suggestion =
    '这两处可以分别采用。\n\n```diff\n@@ -1 +1 @@\n-const compact = 600;\n+const compact = 640;\n@@ -4 +4 @@\n-const gap = 8;\n+const gap = 12;\n```';
typedef _Pages = ({
  PluginView home,
  PluginView settings,
  PluginView chat,
  PluginView modelMenu,
  PluginView refreshedMenu,
  PluginView refreshedChat,
  PluginView modelSearch,
  PluginView noModelMatches,
  PluginView modelMatches,
  PluginView switched,
  PluginView history,
  PluginView record,
  PluginView newQuestion,
  PluginView review,
  ExcerptDestination initialDestination,
  ExcerptDestination modelDestination,
});

Future<_Pages> _installedJourney(String cli, String package) async {
  final directory = await Directory.systemTemp.createTemp('ekdys-agent-');

  final adapter = _JourneyConnection(
    pluginDirectory: '${directory.path}/library',
  );
  final bridge = ClientBridge(connection: adapter);
  try {
    await bridge.start(cli);
    await bridge.library.installSelection(
      await bridge.library.selectPackage(PluginPath(package)),
      null,
    );
    expect(bridge.library.error, isNull);
    final plugin = bridge.library.items.single;
    expect(plugin.hasLogo, isTrue);
    final logo = bridge.library.logo(plugin)!;
    final loaded = Completer<Uint8List>();
    void observe() {
      if (logo.value case final bytes? when !loaded.isCompleted) {
        loaded.complete(bytes);
      }
    }

    logo.addListener(observe);
    final png = await loaded.future
        .timeout(const Duration(seconds: 5))
        .whenComplete(() => logo.removeListener(observe));
    expect(png, await File('$package/resources-0.bin').readAsBytes());
    final codec = await ui.instantiateImageCodec(png);
    try {
      expect(codec.frameCount, 1);
      final frame = await codec.getNextFrame();
      final dimensions = (frame.image.width, frame.image.height);
      frame.image.dispose();
      expect(dimensions, (128, 128));
    } finally {
      codec.dispose();
    }
    Future<void> click(String id) async {
      await bridge.dispatch(
        bridge.view!.actions.singleWhere((a) => a.id == id),
      );
      expect(bridge.error, isNull, reason: 'Action $id');
    }

    Future<void> open({
      required bool allowRequests,
      bool review = false,
    }) async {
      await bridge.enable(plugin, review: review);
      expect(bridge.pendingConsent, isNotNull, reason: bridge.error);
      expect(
        await bridge.consent(bridge.pendingConsent!, [
          if (allowRequests) 'client.https.request',
        ]),
        isTrue,
        reason: bridge.error,
      );
    }

    await open(allowRequests: false);
    expect(bridge.pendingConsent, isNull);
    expect(bridge.status, BridgeStatus.active);
    expect(bridge.view!.actions, isEmpty);
    expect(bridge.view!.input, isNull);
    expect(bridge.view!.text, contains('HTTPS'));
    expect(adapter.launches, 0);
    await bridge.stop();
    await open(allowRequests: true, review: true);
    expect(bridge.status, BridgeStatus.active, reason: bridge.error);
    final home = bridge.view!;
    expect(home.actions.map((a) => a.id), ['settings']);
    await click('settings');
    expect(bridge.view!.page!.notice, isNull);
    await click('back');
    await click('settings');
    expect(adapter.launches, 0);
    final settings = bridge.view!;
    await click(
      'openai',
    ); // built-in providers enter the trusted prompt directly
    expect(adapter.launches, 1);
    expect(bridge.view!.input, isNull);
    expect(bridge.view!.page!.notice, contains('cancelled'));
    await click('custom');
    expect(
      await bridge.submit(bridge.view!, demoGateway),
      isTrue,
      reason: bridge.error,
    );
    expect(bridge.view!.input, isNull);
    await click('configure'); // no trusted prompt installed: cancelled
    expect(bridge.view!.actions.any((a) => a.id == 'configure'), isTrue);
    final opened = Completer<void>();
    final discardedKey = Uint8List.fromList(utf8.encode('synthetic-discard'));
    bridge.httpsCredential = (_, _, cancelled, _) async {
      opened.complete();
      await cancelled;
      return discardedKey;
    };
    final pending = click('configure');
    await opened.future.timeout(const Duration(seconds: 3));
    bridge.cancelHttpsRequest();
    await pending;
    expect(bridge.view!.actions.any((a) => a.id == 'configure'), isTrue);
    expect(discardedKey.every((b) => b == 0), isTrue);
    final keys = <Uint8List>[];
    void provideKey(String expectedRecipient, String expectedTarget) {
      bridge.httpsCredential = (profile, remaining, cancelled, target) async {
        expect(profile.recipient, expectedRecipient);
        expect(target, expectedTarget);
        final bytes = Uint8List.fromList(utf8.encode('synthetic-key'));
        keys.add(bytes);
        return bytes;
      };
    }

    provideKey('$demoGateway/models', demoInference);
    await click('configure');
    expect(bridge.view!.page!.notice, contains('IPv4'));
    expect(bridge.view!.input, isNull);
    expect(keys.single.every((byte) => byte == 0), isTrue);
    expect(bridge.excerptRecipient, isNull);
    final fixture = File('../../plugins/ai-agent/test/reply_fixture.py');
    adapter.fixture = (await fixture.copy('${directory.path}/reply_fixture.py'))
        .path;
    await click('previous');
    await click('previous');
    provideKey(geminiModels, '$geminiModels/{object}:generateContent');
    await click('google');
    expect(bridge.view!.input, isNull);
    expect(
      bridge.view!.actions
          .where((action) => action.id.startsWith('select-model-'))
          .map((action) => action.label),
      [demoModel],
    );
    await click('select-model-0');
    expect(bridge.view!.input!.id, 'ask');
    expect(bridge.view!.page!.composerAction, 'models');
    final initialDestination = bridge.excerptRecipient!;
    await click('settings');
    final beforeRejectedCatalog = bridge.view;
    final invalidCatalogKey = Uint8List.fromList(
      utf8.encode('synthetic-empty-catalog-key'),
    );
    bridge.httpsCredential = (_, _, _, _) async => invalidCatalogKey;
    await bridge.dispatch(
      bridge.view!.actions.singleWhere((a) => a.id == 'google'),
    );
    expect(bridge.error, 'widget_action_declined');
    expect(bridge.view, same(beforeRejectedCatalog));
    expect(bridge.excerptRecipient, same(initialDestination));
    expect(invalidCatalogKey.every((byte) => byte == 0), isTrue);
    expect(utf8.decode(keys.last), 'synthetic-key');
    await click('back');
    expect(
      await bridge.submit(bridge.view!, question),
      isTrue,
      reason: bridge.error,
    );
    expect(bridge.view!.text, answer);
    expect(
      bridge.view!.items.singleWhere((i) => i.id == 'question').text,
      question,
    );
    final chat = bridge.view!;
    expect(chat.page!.composerStatus!.progress, 2500);
    expect(
      chat.page!.composerStatus!.label,
      'Last input: 1020 / 4080 tokens (25%)',
    );
    final beforeModels = adapter.launches;
    await click('models');
    final modelMenu = bridge.view!;
    expect(adapter.launches, beforeModels);
    expect(modelMenu.page!.menu, isTrue);
    expect(modelMenu.input, isNull);
    expect(modelMenu.page!.selectedAction, 'select-model-0');
    List<String> modelLabels(PluginView page) => page.actions
        .where((action) => action.id.startsWith('select-model-'))
        .map((action) => action.label)
        .toList();
    expect(modelLabels(modelMenu), [demoModel]);
    var refreshPrompts = 0;
    bridge.httpsCredential = (_, _, _, _) async {
      refreshPrompts++;
      return null;
    };
    final changedTarget = File('${directory.path}/change-read-target');
    await changedTarget.create();
    await click('refresh-models');
    expect(bridge.view!.page!.notice, isNotNull);
    expect(modelLabels(bridge.view!), [demoModel]);
    expect(bridge.excerptRecipient, same(initialDestination));
    expect(await File('${directory.path}/read-key-received').exists(), isFalse);
    await changedTarget.delete();
    await click('refresh-models');
    final refreshedMenu = bridge.view!;
    expect(refreshPrompts, 0);
    expect(adapter.launches, beforeModels + 2);
    expect(refreshedMenu.page!.menu, isTrue);
    expect(refreshedMenu.page!.selectedAction, 'select-model-0');
    expect(refreshedMenu.page!.notice, 'Model list refreshed.');
    expect(modelLabels(refreshedMenu), [demoModel, secondModel]);
    expect(bridge.excerptRecipient, same(initialDestination));
    expect(utf8.decode(keys.last), 'synthetic-key');
    await click('back');
    final refreshedChat = bridge.view!;
    expect(refreshedChat.input!.https, chat.input!.https);
    expect(refreshedChat.text, answer);
    expect(
      refreshedChat.page!.composerStatus!.progress,
      chat.page!.composerStatus!.progress,
    );
    await click('models');
    expect(bridge.view!.page!.selectedAction, 'select-model-0');
    final beforeSearch = adapter.launches;
    await click('search-models');
    final modelSearch = bridge.view!;
    expect(modelSearch.input!.id, 'model-query');
    expect(modelSearch.input!.https, isNull);
    expect(
      await bridge.submit(modelSearch, unmatchedQuery),
      isTrue,
      reason: bridge.error,
    );
    final noModelMatches = bridge.view!;
    expect(modelLabels(noModelMatches), isEmpty);
    expect(noModelMatches.text, 'No matches in the loaded model list.');
    expect(
      await bridge.submit(noModelMatches, modelQuery),
      isTrue,
      reason: bridge.error,
    );
    final modelMatches = bridge.view!;
    expect(modelLabels(modelMatches), [secondModel]);
    expect(adapter.launches, beforeSearch);
    expect(bridge.excerptRecipient, same(initialDestination));
    await click('select-model-1');
    final switched = bridge.view!;
    final modelDestination = bridge.excerptRecipient!;
    expect(keys.length, 2);
    expect(
      jsonDecode(switched.input!.https!)['recipient'],
      '$geminiModels/$secondModel:generateContent',
    );
    expect(initialDestination.profile.label, demoModel);
    expect(modelDestination.profile.label, secondModel);
    expect(
      initialDestination.profile.recipient,
      isNot(modelDestination.profile.recipient),
    );
    expect(identical(initialDestination, modelDestination), isFalse);
    expect(await bridge.submit(bridge.view!, bindingQuestion), isFalse);
    expect(bridge.view!.page!.notice, isNotNull);
    expect(
      await File('${directory.path}/binding-key-received').exists(),
      isFalse,
    );
    expect(identical(bridge.excerptRecipient, modelDestination), isTrue);
    expect(
      await bridge.submit(
        bridge.view!,
        changeQuestion,
        excerpt: LocalExcerpt(initialDestination, 'other.txt', 3, 'unapproved'),
      ),
      isFalse,
    );
    expect(
      await bridge.submit(
        bridge.view!,
        changeQuestion,
        excerpt: LocalExcerpt(
          modelDestination,
          'private-test-name.txt',
          3,
          'const gap = 8;',
        ),
      ),
      isTrue,
    );
    final review = bridge.view!;
    expect(review.text, suggestion);
    expect(review.page!.composerStatus!.progress, isNull);
    expect(review.page!.composerStatus!.label, 'Last input: 2040 tokens');
    final marker = File('${directory.path}/stop-ready');
    final stopped = bridge.submit(bridge.view!, stopQuestion);
    final wait = Stopwatch()..start();
    while (!await marker.exists() || (await marker.length()) == 0) {
      if (wait.elapsed > const Duration(seconds: 5)) {
        fail('The synthetic request subprocess did not receive the request.');
      }
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
    final pid = int.parse(await marker.readAsString());
    bridge.cancelHttpsRequest();
    expect(await stopped.timeout(const Duration(seconds: 3)), isFalse);
    expect(bridge.view!.page!.notice, contains('may have received and billed'));
    expect(
      bridge.view!.localizations['zh']!.labels['page.notice'],
      contains('可能已计费'),
    );
    expect(bridge.view!.text, suggestion);
    expect((await Process.run('/bin/ps', ['-p', '$pid'])).exitCode, 1);
    await click('history');
    final history = bridge.view!;
    expect(history.page!.headerAction, 'new-question');
    expect(
      history.actions
          .where((a) => a.id.startsWith('record-'))
          .map((a) => a.label),
      [changeQuestion, question],
    );
    await click('record-1');
    final record = bridge.view!;
    expect(record.text, answer);
    expect(record.input, isNull);
    expect(record.page!.detail, 'Google · Gemini · $demoModel');
    await click('history');
    await click('back');
    expect(bridge.view!.text, suggestion);
    await click('history');
    await click('new-question');
    final newQuestion = bridge.view!;
    expect(newQuestion.items, isEmpty);
    expect(newQuestion.input!.https, switched.input!.https);
    await click('history');
    expect(
      bridge.view!.actions.where((a) => a.id.startsWith('record-')).length,
      2,
    );
    await bridge.stop();
    expect(keys.every((key) => key.every((byte) => byte == 0)), isTrue);
    return (
      home: home,
      settings: settings,
      chat: chat,
      modelMenu: modelMenu,
      refreshedMenu: refreshedMenu,
      refreshedChat: refreshedChat,
      modelSearch: modelSearch,
      noModelMatches: noModelMatches,
      modelMatches: modelMatches,
      switched: switched,
      review: review,
      history: history,
      record: record,
      newQuestion: newQuestion,
      initialDestination: initialDestination,
      modelDestination: modelDestination,
    );
  } finally {
    await bridge.close();
    bridge.dispose();
    await directory.delete(recursive: true);
  }
}

void main() {
  const cli = String.fromEnvironment('EKDYS_TEST_CLI');
  const package = String.fromEnvironment('EKDYS_TEST_AGENT_PACKAGE');
  const capture = String.fromEnvironment('EKDYS_TEST_CAPTURE_DIR');
  if (capture.isEmpty) {
    TestWidgetsFlutterBinding.ensureInitialized();
  } else {
    _ScreenshotBinding();
  }
  testWidgets(
    'installed workspace fetches models and renders the composer at both widths',
    (tester) async {
      final pages = await tester.runAsync(
        () => _installedJourney(cli, package),
      );
      if (pages == null) return;
      final preview = _PreviewBridge()
        ..status = BridgeStatus.active
        ..routes[(pages.chat, 'models')] = pages.modelMenu
        ..routes[(pages.modelMenu, 'refresh-models')] = pages.refreshedMenu
        ..routes[(pages.refreshedMenu, 'back')] = pages.refreshedChat
        ..routes[(pages.refreshedChat, 'models')] = pages.refreshedMenu
        ..routes[(pages.refreshedMenu, 'search-models')] = pages.modelSearch
        ..searches[(pages.modelSearch, unmatchedQuery)] = pages.noModelMatches
        ..searches[(pages.modelSearch, modelQuery)] = pages.modelMatches
        ..searches[(pages.noModelMatches, modelQuery)] = pages.modelMatches
        ..routes[(pages.modelMatches, 'back-to-models')] = pages.refreshedMenu
        ..routes[(pages.modelMatches, 'select-model-1')] = pages.switched
        ..routes[(pages.refreshedMenu, 'select-model-1')] = pages.switched
        ..routes[(pages.history, 'record-1')] = pages.record
        ..routes[(pages.history, 'new-question')] = pages.newQuestion
        ..destinations[pages.chat] = pages.initialDestination
        ..destinations[pages.modelMenu] = pages.initialDestination
        ..destinations[pages.refreshedMenu] = pages.initialDestination
        ..destinations[pages.refreshedChat] = pages.initialDestination
        ..destinations[pages.switched] = pages.modelDestination
        ..destinations[pages.newQuestion] = pages.modelDestination
        ..destinations[pages.review] = pages.modelDestination;
      addTearDown(preview.dispose);
      final frame = GlobalKey();
      final chinese = ClientStrings.resolve(const Locale('zh'));
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      if (capture.isNotEmpty) {
        await tester.runAsync(() async {
          for (final (family, path) in [
            ('monospace', const String.fromEnvironment('EKDYS_TEST_MONO')),
            ('Preview', const String.fromEnvironment('EKDYS_TEST_FONT')),
            ('MaterialIcons', const String.fromEnvironment('EKDYS_TEST_ICONS')),
          ]) {
            final loader = FontLoader(family)
              ..addFont(File(path).readAsBytes().then(ByteData.sublistView));
            await loader.load();
          }
        });
      }
      Future<void> capturePage(String name) async {
        if (capture.isEmpty) return;
        final boundary =
            frame.currentContext!.findRenderObject()! as RenderRepaintBoundary;
        await tester.runAsync(() async {
          final image = await boundary.toImage(pixelRatio: 1.5);
          try {
            final data = (await image.toByteData(
              format: ui.ImageByteFormat.png,
            ))!;
            final file = File('$capture/$name.png');
            await file.parent.create(recursive: true);
            await file.writeAsBytes(
              data.buffer.asUint8List(data.offsetInBytes, data.lengthInBytes),
            );
          } finally {
            image.dispose();
          }
        });
      }

      Future<void> render(
        PluginView page,
        Size size,
        String name, {
        ClientStrings? strings,
        Brightness brightness = Brightness.light,
        double textScale = 1,
      }) async {
        tester.view.physicalSize = size;
        preview.view = page;
        final theme = clientTheme(
          brightness,
          capture.isEmpty
              ? ThemeDocument.standard
              : ThemeDocument.read({
                  'name': 'Preview',
                  'fontFamily': 'Preview',
                }),
        );
        await tester.pumpWidget(
          MaterialApp(
            theme: theme,
            builder: (context, child) => RepaintBoundary(
              key: frame,
              child: MediaQuery(
                data: MediaQuery.of(context)
                    .copyWith(textScaler: TextScaler.linear(textScale)),
                child: child!,
              ),
            ),
            home: Scaffold(
              body: ListenableBuilder(
                listenable: preview,
                builder: (_, _) => PluginWorkspace(
                  bridge: preview,
                  strings: strings ?? chinese,
                ),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
        await capturePage(name);
      }

      await render(pages.home, const Size(800, 500), 'welcome');
      expect(find.text('选择提供方'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('action-settings')).hitTestable(),
        findsOneWidget,
      );
      await render(pages.settings, const Size(740, 550), 'providers');
      expect(
        find.byKey(const ValueKey('action-custom')).hitTestable(),
        findsOneWidget,
      );
      await render(pages.settings, const Size(360, 580), 'providers-compact');
      expect(
        find.byKey(const ValueKey('action-custom')).hitTestable(),
        findsOneWidget,
      );
      await render(pages.chat, const Size(940, 530), 'chat-desktop');
      expect(find.text(question), findsOneWidget);
      expect(
        find.text(
          "final width = constraints.maxWidth;\nreturn width < 640\n    ? CompactView()\n    : SplitView();",
        ),
        findsOneWidget,
      );
      final input = find.byKey(const ValueKey('plugin-input'));
      final submit = find.byKey(const ValueKey('plugin-submit'));
      final modelSelector = find.byKey(const ValueKey('action-models'));
      final attach = find.byKey(const ValueKey('plugin-compose-attach'));
      final menu = find.byKey(const ValueKey('plugin-page-menu'));
      final usage = find.byKey(const ValueKey('plugin-composer-status'));
      final usageCard = find.byKey(
        const ValueKey('plugin-composer-status-card'),
      );
      expect(modelSelector.hitTestable(), findsOneWidget);
      expect(
        find.descendant(of: modelSelector, matching: find.text(demoModel)),
        findsOneWidget,
      );
      expect(attach.hitTestable(), findsOneWidget);
      expect(
        find.descendant(of: attach, matching: find.byIcon(Icons.add_rounded)),
        findsOneWidget,
      );
      final wideHeight = tester.getSize(input).height;
      expect(
        tester.getBottomLeft(input).dy,
        lessThan(tester.getCenter(submit).dy),
      );
      expect(
        tester.getCenter(attach).dx,
        lessThan(tester.getCenter(modelSelector).dx),
      );
      expect(
        tester.getTopRight(modelSelector).dx,
        lessThanOrEqualTo(tester.getTopLeft(submit).dx),
      );
      expect(
        tester.getCenter(modelSelector).dy,
        closeTo(tester.getCenter(submit).dy, 2),
      );
      expect(usage.hitTestable(), findsOneWidget);
      expect(find.byTooltip('上次输入：1020 / 4080 token（25%）'), findsOneWidget);
      final meter = find.descendant(
        of: usage,
        matching: find.byType(CircularProgressIndicator),
      );
      expect(tester.widget<CircularProgressIndicator>(meter).value, 0.25);
      await tester.tap(usage);
      await tester.pumpAndSettle();
      expect(usageCard.hitTestable(), findsOneWidget);
      expect(
        find.descendant(
          of: usageCard,
          matching: find.text('上次输入：1020 / 4080 token（25%）'),
        ),
        findsOneWidget,
      );
      final usageBar = find.descendant(
        of: usageCard,
        matching: find.byType(LinearProgressIndicator),
      );
      expect(tester.widget<LinearProgressIndicator>(usageBar).value, 0.25);
      await capturePage('context-usage');
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(usageCard, findsNothing);
      expect(
        tester.getCenter(usage).dx,
        lessThan(tester.getCenter(modelSelector).dx),
      );
      await render(
        pages.chat,
        const Size(940, 530),
        'chat-desktop-dark',
        brightness: Brightness.dark,
      );
      const draft = '模型切换前写下的草稿';
      await tester.enterText(input, draft);
      await tester.tap(modelSelector);
      await tester.pumpAndSettle();
      expect(find.text(question), findsOneWidget);
      expect(tester.widget<TextField>(input).controller!.text, draft);
      expect(menu.hitTestable(), findsOneWidget);
      expect(
        tester.getBottomLeft(menu).dy,
        lessThanOrEqualTo(tester.getCenter(modelSelector).dy),
      );
      final selectedModel = find.byKey(const ValueKey('action-select-model-0'));
      final alternateModel = find.byKey(
        const ValueKey('action-select-model-1'),
      );
      final refresh = find.byKey(const ValueKey('action-refresh-models'));
      expect(alternateModel, findsNothing);
      expect(refresh.hitTestable(), findsOneWidget);
      await tester.tap(refresh);
      await tester.pumpAndSettle();
      expect(menu.hitTestable(), findsOneWidget);
      expect(alternateModel.hitTestable(), findsOneWidget);
      expect(find.text('模型列表已刷新。'), findsOneWidget);
      expect(tester.widget<TextField>(input).controller!.text, draft);
      expect(
        find.descendant(
          of: selectedModel,
          matching: find.byIcon(Icons.check_rounded),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: alternateModel,
          matching: find.byIcon(Icons.check_rounded),
        ),
        findsNothing,
      );
      await capturePage('model-dropdown');
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      expect(menu, findsNothing);
      expect(tester.widget<TextField>(input).controller!.text, draft);
      await tester.tap(modelSelector);
      await tester.pumpAndSettle();
      final searchModels = find.byKey(const ValueKey('action-search-models'));
      expect(searchModels.hitTestable(), findsOneWidget);
      await tester.tap(searchModels);
      await tester.pumpAndSettle();
      expect(find.text('搜索模型'), findsOneWidget);
      await tester.enterText(input, unmatchedQuery);
      await tester.pump();
      await tester.tap(submit);
      await tester.pumpAndSettle();
      expect(preview.view, pages.noModelMatches);
      expect(find.text('已加载的模型列表中没有匹配项。'), findsOneWidget);
      await tester.enterText(input, modelQuery);
      await tester.pump();
      await tester.tap(submit);
      await tester.pumpAndSettle();
      expect(preview.view, pages.modelMatches);
      expect(tester.widget<TextField>(input).controller!.text, isEmpty);
      expect(find.text('匹配 returned'), findsOneWidget);
      expect(selectedModel, findsNothing);
      expect(alternateModel.hitTestable(), findsOneWidget);
      await capturePage('model-search-desktop');
      await tester.tap(alternateModel);
      await tester.pumpAndSettle();
      expect(preview.view, pages.switched);
      expect(tester.widget<TextField>(input).controller!.text, draft);
      expect(find.byTooltip('上次输入：1020 / 4080 token（25%）'), findsNothing);
      expect(
        find.descendant(of: modelSelector, matching: find.text(secondModel)),
        findsOneWidget,
      );
      await tester.enterText(input, '');
      await render(pages.chat, const Size(940, 530), 'chat-desktop');
      final selection = showDialog<LocalExcerpt>(
        context: tester.element(find.byType(PluginWorkspace)),
        builder: (_) => ExcerptPicker(
          lines: const [
            'class Layout {',
            '  // List spacing',
            '  static const gap = 8;',
            '  static const compact = 600;',
            '}',
          ],
          name: 'layout.dart',
          recipient: preview.excerptRecipient!,
          strings: chinese,
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey(('excerpt-line', 3))));
      await tester.tap(find.byKey(const ValueKey(('excerpt-line', 4))));
      await tester.pumpAndSettle();
      await capturePage('excerpt');
      await tester.tap(find.text(chinese.excerptAttach));
      await tester.pumpAndSettle();
      final selected = await selection;
      expect(
        selected?.text,
        '  static const gap = 8;\n  static const compact = 600;',
      );
      expect(selected?.lastLine, 4);
      await render(pages.refreshedChat, const Size(360, 660), 'chat-compact');
      expect(tester.getSize(input).height, lessThan(wideHeight));
      expect(modelSelector.hitTestable(), findsOneWidget);
      expect(attach.hitTestable(), findsOneWidget);
      await tester.tap(modelSelector);
      await tester.pumpAndSettle();
      expect(menu.hitTestable(), findsOneWidget);
      expect(alternateModel.hitTestable(), findsOneWidget);
      await capturePage('model-dropdown-compact');
      await tester.tapAt(const Offset(15, 110));
      await tester.pumpAndSettle();
      expect(menu, findsNothing);
      expect(
        find.byKey(const ValueKey('plugin-input')).hitTestable(),
        findsOneWidget,
      );
      expect(
        find.byKey(const ValueKey('action-settings')).hitTestable(),
        findsOneWidget,
      );
      expect(
        tester.getBottomLeft(find.byKey(const ValueKey('plugin-text'))).dy,
        lessThan(
          tester.getTopLeft(find.byKey(const ValueKey('plugin-input'))).dy,
        ),
      );
      tester.view.physicalSize = const Size(320, 480);
      await tester.pumpAndSettle();
      await tester.tap(modelSelector);
      await tester.pumpAndSettle();
      expect(menu.hitTestable(), findsOneWidget);
      expect(alternateModel.hitTestable(), findsOneWidget);
      await capturePage('model-dropdown-320');
      await tester.tap(searchModels);
      await tester.pumpAndSettle();
      expect(find.text('搜索模型'), findsOneWidget);
      await tester.enterText(input, modelQuery);
      await tester.pump();
      await tester.tap(submit);
      await tester.pumpAndSettle();
      expect(preview.view, pages.modelMatches);
      expect(alternateModel.hitTestable(), findsOneWidget);
      await capturePage('model-search-compact');
      await tester.tap(find.byKey(const ValueKey('action-back-to-models')));
      await tester.pumpAndSettle();
      expect(menu.hitTestable(), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('action-back')));
      await tester.pumpAndSettle();
      expect(menu, findsNothing);
      final editorTop = tester.getTopLeft(
        find.byKey(const ValueKey('plugin-input')),
      );
      await tester.drag(
        find.byType(SingleChildScrollView).first,
        const Offset(0, -450),
      );
      await tester.pumpAndSettle();
      expect(
        tester.getTopLeft(find.byKey(const ValueKey('plugin-input'))),
        editorTop,
      );
      expect(
        tester.getBottomLeft(find.byKey(const ValueKey('plugin-text'))).dy,
        lessThan(editorTop.dy),
      );
      final historyAction = find.byKey(const ValueKey('action-history'));
      expect(historyAction.hitTestable(), findsOneWidget);
      await tester.enterText(input, stopQuestion);
      await tester.pump();
      expect(tester.widget<IconButton>(submit).onPressed, isNotNull);
      await tester.tap(submit);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));
      final stop = find.text(chinese.stopPluginRequest);
      expect(stop.hitTestable(), findsOneWidget);
      expect(find.text(chinese.waitingForPluginResult), findsOneWidget);
      expect(historyAction, findsNothing);
      expect(tester.widget<IconButton>(submit).onPressed, isNull);
      await capturePage('waiting-compact');
      await tester.tap(stop);
      await tester.pumpAndSettle();
      expect(preview.stops, 1);
      expect(stop, findsNothing);
      expect(tester.widget<TextField>(input).controller!.text, stopQuestion);
      expect(tester.widget<IconButton>(submit).onPressed, isNotNull);
      final startQuestion = find.byKey(const ValueKey('action-new-question'));
      final latestRecord = find.byKey(const ValueKey('action-record-0'));
      final olderRecord = find.byKey(const ValueKey('action-record-1'));
      for (final (width, suffix) in [(780.0, 'desktop'), (320.0, 'compact')]) {
        await render(pages.history, Size(width, 480), 'history-$suffix');
        expect(find.text('最近提问'), findsOneWidget);
        expect(startQuestion.hitTestable(), findsOneWidget);
        expect(
          tester.getTopLeft(startQuestion).dy,
          lessThan(tester.getTopLeft(latestRecord).dy),
        );
        for (final (row, label) in [
          (latestRecord, changeQuestion),
          (olderRecord, question),
        ]) {
          expect(row.hitTestable(), findsOneWidget);
          expect(
            find.descendant(of: row, matching: find.text(label)),
            findsOneWidget,
          );
        }
        expect(find.textContaining('Google · Gemini'), findsNothing);
        expect(find.textContaining(demoModel), findsNothing);
        expect(find.textContaining(secondModel), findsNothing);
        await tester.tap(olderRecord);
        await tester.pumpAndSettle();
        await capturePage('record-$suffix');
        expect(find.text('Google · Gemini · demo-chat'), findsOneWidget);
        expect(find.text(question), findsOneWidget);
        expect(input, findsNothing);
      }
      await render(pages.history, const Size(320, 480), 'history-compact');
      await tester.tap(startQuestion);
      await tester.pumpAndSettle();
      expect(preview.view, pages.newQuestion);
      expect(input.hitTestable(), findsOneWidget);
      expect(find.text(question), findsNothing);
      await render(
        pages.record,
        const Size(780, 480),
        'record-english',
        strings: ClientStrings.resolve(const Locale('en')),
      );
      expect(find.text('Question record'), findsNWidgets(2));
      expect(find.text('Google · Gemini · demo-chat'), findsOneWidget);
      expect(find.text(question), findsOneWidget);
      expect(find.textContaining('按工作区的可用宽度切换布局'), findsOneWidget);
      await render(pages.chat, const Size(680, 260), 'chat-short');
      expect(input.hitTestable(), findsOneWidget);
      final actionsMenu = find.byTooltip(chinese.pluginActions);
      expect(actionsMenu.hitTestable(), findsOneWidget);
      await tester.tap(actionsMenu);
      await tester.pumpAndSettle();
      expect(historyAction.hitTestable(), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      await render(
        pages.chat,
        const Size(320, 480),
        'chat-large-text',
        textScale: 2,
      );
      expect(input.hitTestable(), findsOneWidget);
      expect(historyAction.hitTestable(), findsOneWidget);
      addTearDown(tester.view.resetViewInsets);
      tester.view.viewInsets = const FakeViewPadding(bottom: 250);
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(input.hitTestable(), findsOneWidget);
      expect(modelSelector.hitTestable(), findsOneWidget);
      expect(attach.hitTestable(), findsOneWidget);
      expect(actionsMenu.hitTestable(), findsOneWidget);
      tester.view.resetViewInsets();
      // The simulated document grant exercises the same UI on every desktop.
      {
        const channel = MethodChannel('app.ekdys/client');
        const base = 'const compact = 600;\n\n// Layout\nconst gap = 8;\n';
        var disk = base, revision = 1;
        final messenger = tester.binding.defaultBinaryMessenger;
        messenger.setMockMethodCallHandler(channel, (call) async {
          if (call.method == 'reviewedDocumentMode') return 'inPlace';
          if (call.method == 'chooseReviewedDocument') {
            return {
              'token': 'test',
              'name': 'layout.dart',
              'revision': '$revision',
              'data': utf8.encode(disk),
            };
          }
          if (call.method == 'saveReviewedDocument') {
            final args = call.arguments as Map;
            expect(args['token'], 'test');
            if (args['revision'] != '$revision') {
              throw PlatformException(code: 'document_changed');
            }
            disk = utf8.decode(args['data'] as Uint8List);
            return '${++revision}';
          }
          return null;
        });
        addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
        await render(pages.review, const Size(760, 620), 'proposal');
        expect(find.byTooltip('上次输入：2040 token'), findsOneWidget);
        expect(meter, findsNothing);
        await tester.tap(usage);
        await tester.pumpAndSettle();
        expect(usageCard.hitTestable(), findsOneWidget);
        expect(
          find.descendant(
            of: usageCard,
            matching: find.text('上次输入：2040 token'),
          ),
          findsOneWidget,
        );
        expect(usageBar, findsNothing);
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pumpAndSettle();
        await tester.tap(find.text(chinese.reviewChanges));
        await tester.pumpAndSettle();
        expect(find.text(chinese.reviewApply), findsNWidgets(2));
        await tester.tap(find.byKey(const ValueKey('review-open-file')));
        await tester.pumpAndSettle();
        await tester.tap(find.text(chinese.reviewApply).first);
        await tester.pumpAndSettle();
        expect(disk, base.replaceFirst('600', '640'));
        expect(find.text(chinese.reviewUndo), findsOneWidget);
        await tester.tap(find.text(chinese.reviewSkip).last);
        await tester.pumpAndSettle();
        expect(find.text(chinese.reviewRestore), findsOneWidget);
        await capturePage('review');
        tester.view.physicalSize = const Size(360, 580);
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
        await capturePage('review-compact');
        await tester.tap(find.byKey(const ValueKey('review-back')));
        await tester.pumpAndSettle();
        await tester.tap(find.byTooltip(chinese.reviewChanges));
        await tester.pumpAndSettle();
        expect(find.text(chinese.reviewRestore), findsOneWidget);
        await tester.tap(find.text(chinese.reviewUndo));
        await tester.pumpAndSettle();
        expect(disk, base);
        disk = base.replaceFirst('600', '800');
        revision++;
        await tester.tap(find.text(chinese.reviewApply));
        await tester.pumpAndSettle();
        expect(find.text(chinese.reviewError('changed')), findsOneWidget);
        expect(disk, base.replaceFirst('600', '800'));
        await tester.tap(find.byKey(const ValueKey('review-back')));
        await tester.pumpAndSettle();
      }
    },
    skip: cli.isEmpty || package.isEmpty,
  );
}
