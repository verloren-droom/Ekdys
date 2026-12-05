import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/plugin_view.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/navigation/client_navigation.dart';
import 'package:ekdys_client/widgets/navigation/client_status_bar.dart';
import 'package:ekdys_client/widgets/navigation/navigation_entry.dart';
import 'package:ekdys_client/widgets/workspace/plugin_workspace.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/drag.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(loadClientLanguages);

  testWidgets(
    'ordinary plugin list rows use the selected language with a text fallback',
    (tester) async {
      final bridge = ClientBridge()
        ..status = BridgeStatus.active
        ..view = PluginView.parse({
          'revision': 1,
          'view': {
            'text': 'Details',
            'actions': [],
            'items': [
              {'id': 'role', 'text': 'Owner'},
              {'id': 'account', 'text': 'Account ID'},
            ],
            'localizations': {
              'zh': {
                'text': '详情',
                'trayLabel': '插件',
                'navigationLabel': '资料',
                'navigationEmptyText': '暂无资料',
                'labels': {'item.role': '群主'},
              },
            },
          },
        });
      addTearDown(bridge.dispose);
      Future<void> show(String language) => tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PluginWorkspace(
              bridge: bridge,
              strings: ClientStrings.resolve(Locale(language)),
            ),
          ),
        ),
      );

      await show('zh');
      expect(find.text('群主'), findsOneWidget);
      expect(find.text('Account ID'), findsOneWidget);
      await show('en');
      expect(find.text('Owner'), findsOneWidget);
      expect(find.text('群主'), findsNothing);
    },
  );

  testWidgets('the focused plugin sample expires and clears on disconnect', (
    tester,
  ) async {
    final strings = ClientStrings.resolve(const Locale('en'));
    Widget page(bool connected) => MaterialApp(
      home: Scaffold(
        bottomNavigationBar: ClientStatusBar(
          strings: strings,
          busy: false,
          showConnection: true,
          connected: connected,
          connectionOrigin: 'https://localhost:9000',
          traffic: connected
              ? const (uploaded: 1024, downloaded: 2048, elapsedMicros: 1000000)
              : null,
        ),
      ),
    );

    await tester.pumpWidget(page(true));
    expect(find.byIcon(Icons.cloud_done_outlined), findsOneWidget);
    expect(find.text('↑ 1.0 KiB/s'), findsOneWidget);
    expect(find.text('↓ 2.0 KiB/s'), findsOneWidget);
    await tester.pump(const Duration(seconds: 3));
    expect(find.text('↑ 0 B/s'), findsOneWidget);
    expect(find.text('↓ 0 B/s'), findsOneWidget);
    await tester.pumpWidget(page(false));
    await tester.pumpWidget(page(true));
    expect(find.text('↑ 1.0 KiB/s'), findsOneWidget);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pump();
    expect(find.text('↑ 0 B/s'), findsOneWidget);
    await tester.pumpWidget(page(false));
    expect(find.byIcon(Icons.cloud_off_outlined), findsOneWidget);
    expect(find.text('↑ —'), findsOneWidget);
    expect(find.text('↓ —'), findsOneWidget);
  });

  testWidgets(
    'plugin status controls collapse independently and dispatch current declared actions',
    (tester) async {
      final strings = ClientStrings.resolve(const Locale('en'));
      var dispatched = '';
      Widget page({bool active = false, bool busy = false}) => MaterialApp(
        home: Scaffold(
          bottomNavigationBar: ClientStatusBar(
            strings: strings,
            busy: busy,
            view: active
                ? const PluginView(
                    1,
                    'Content',
                    [PluginAction('increment', 'Increment')],
                    statusItems: [
                      PluginStatusItem(
                        'count',
                        'Refresh',
                        icon: PluginStatusIcon.sync,
                        count: 1007,
                        action: 'increment',
                      ),
                      PluginStatusItem(
                        'empty',
                        'No requests',
                        icon: PluginStatusIcon.inbox,
                        count: 0,
                      ),
                      PluginStatusItem('message', 'Ready'),
                    ],
                    localizations: {
                      'en': (
                        text: 'Content',
                        trayLabel: 'Plugin',
                        navigationLabel: 'Entries',
                        navigationEmptyText: 'Empty',
                        labels: {'status.count': 'Refresh items'},
                      ),
                    },
                  )
                : null,
            onAction: (action) => dispatched = action.id,
          ),
        ),
      );
      await tester.pumpWidget(page(busy: true));
      await tester.pumpAndSettle();
      expect(find.byIcon(Icons.circle), findsNothing);
      expect(find.text('CLI disconnected'), findsNothing);
      expect(find.text(strings.working), findsNothing);
      expect(find.byKey(const ValueKey('status-server')), findsNothing);
      expect(find.byKey(const ValueKey('status-bandwidth')), findsNothing);
      await tester.pumpWidget(page(active: true));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('status-server')), findsNothing);
      expect(find.byKey(const ValueKey('status-bandwidth')), findsNothing);
      await tester.tap(find.byKey(const ValueKey('plugin-status-count')));
      expect(dispatched, 'increment');
      expect(find.text('Plugin running'), findsNothing);
      final toggle = find.byKey(const ValueKey('toggle-plugin-status'));
      final bar = find.byKey(const ValueKey('client-status-bar'));
      final expanded = tester.getRect(toggle);
      expect(expanded.left - tester.getRect(bar).left, closeTo(16, 1));
      expect(
        tester.getRect(find.text('Ready')).left,
        greaterThan(expanded.right),
      );
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('plugin-status-count')), findsNothing);
      expect(tester.getRect(toggle).left, expanded.left);
      expect(find.text('Plugin running'), findsNothing);
      await tester.tap(find.byKey(const ValueKey('toggle-plugin-status')));
      await tester.pumpAndSettle();
      expect(find.text('Ready'), findsOneWidget);
      expect(find.byTooltip('dev.ekdys.test: Ready'), findsNothing);
      expect(find.text('Refresh items'), findsNothing);
      expect(find.text('999+'), findsOneWidget);
      expect(find.byTooltip('Refresh items (1007)'), findsOneWidget);
      expect(find.byKey(const ValueKey('plugin-status-empty')), findsNothing);
      expect(find.byIcon(Icons.sync_rounded), findsOneWidget);
      await tester.pumpWidget(page(active: true, busy: true));
      await tester.pumpAndSettle();
      final refresh = find.byKey(const ValueKey('plugin-status-count'));
      expect(tester.widget<IconButton>(refresh).onPressed, isNull);
      await tester.pumpWidget(page());
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('toggle-plugin-status')), findsNothing);
      expect(find.text('Ready'), findsNothing);
      expect(find.text('Plugin stopped'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('status drag sorts other items and opens a menu on return', (
    tester,
  ) async {
    final order = ValueNotifier<List<String>>([]);
    addTearDown(order.dispose);
    var actionCount = 0;
    const view = PluginView(
      1,
      'Content',
      [PluginAction('increment', 'Increment')],
      statusItems: [
        PluginStatusItem('count', 'Count', action: 'increment'),
        PluginStatusItem('ready', 'Ready'),
      ],
    );
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          bottomNavigationBar: ValueListenableBuilder(
            valueListenable: order,
            builder: (context, ids, _) => ClientStatusBar(
              strings: ClientStrings.resolve(const Locale('en')),
              busy: false,
              view: view,
              pluginOrder: ids,
              onAction: (_) => actionCount++,
              onPluginOrderChanged: (next) => order.value = next,
            ),
          ),
        ),
      ),
    );
    final count = find.byKey(const ValueKey('plugin-status-count'));
    final ready = find.byKey(const ValueKey('plugin-status-ready'));
    final collapse = find.byKey(const ValueKey('status-collapse'));
    await longPressDrag(tester, ready, count);
    expect(order.value, ['ready', 'count']);
    expect(collapse, findsNothing);

    final original = tester.getCenter(count);
    final outside = original.translate(0, -64);
    Future<void> holdOutside({
      bool returnToItem = false,
      bool cancel = false,
    }) async {
      final gesture = await tester.startGesture(original);
      await tester.pump(const Duration(milliseconds: 650));
      await gesture.moveTo(outside);
      await tester.pump();
      if (returnToItem) {
        await gesture.moveTo(original);
        await tester.pump();
      }
      if (cancel) {
        await gesture.cancel();
      } else {
        await gesture.up();
      }
      await tester.pumpAndSettle();
    }

    await holdOutside();
    await holdOutside(returnToItem: true, cancel: true);
    expect(collapse, findsNothing);
    expect(order.value, ['ready', 'count']);
    expect(actionCount, 0);

    await holdOutside(returnToItem: true);
    expect(collapse, findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('status-move-first')));
    await tester.pumpAndSettle();
    expect(order.value, ['count', 'ready']);
    expect(actionCount, 0);
    await tester.tap(count);
    expect(actionCount, 1);

    await tester.longPress(count);
    await tester.pumpAndSettle();
    await tester.tap(collapse);
    await tester.pumpAndSettle();
    expect(count, findsNothing);
    expect(find.byKey(const ValueKey('toggle-plugin-status')), findsOneWidget);
  });

  testWidgets(
    'long press reorders each navigation group and rejects crossing its boundary',
    (tester) async {
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final strings = ClientStrings.resolve(const Locale('en'));
      final key = GlobalKey();
      final orders = ValueNotifier(<NavigationGroup, List<String>>{});
      addTearDown(orders.dispose);
      Widget page(bool horizontal) {
        final navigation = ValueListenableBuilder(
          valueListenable: orders,
          builder: (context, order, _) => ClientNavigation(
            key: key,
            strings: strings,
            horizontal: horizontal,
            compact: false,
            pluginOrder: order[NavigationGroup.plugin] ?? const [],
            builtInOrder: order[NavigationGroup.builtIn] ?? const [],
            onOrderChanged: (group, ids) =>
                orders.value = {...order, group: ids},
            onAccountAction: () {},
            pluginEntries: [
              for (final id in ['a', 'b', 'c'])
                NavigationItem(id: id, label: 'Tool $id', onPressed: () {}),
            ],
            builtInEntries: [
              for (final id in ['plugins', 'settings'])
                NavigationItem(
                  id: id,
                  label: id,
                  icon: Icons.settings_outlined,
                  onPressed: () {},
                ),
            ],
          ),
        );
        return MaterialApp(
          home: Scaffold(
            body: horizontal ? null : Row(children: [navigation]),
            bottomNavigationBar: horizontal ? navigation : null,
          ),
        );
      }

      Future<void> drag(String from, String to) => longPressDrag(
        tester,
        find.byKey(ValueKey('navigation-$from')),
        find.byKey(ValueKey('navigation-$to')),
      );

      tester.view.physicalSize = const Size(1280, 800);
      await tester.pumpWidget(page(false));
      await tester.pumpAndSettle();
      await drag('c', 'a');
      double y(String id) =>
          tester.getTopLeft(find.byKey(ValueKey('navigation-$id'))).dy;
      expect(y('c'), lessThan(y('a')));
      await drag('settings', 'plugins');
      expect(y('settings'), lessThan(y('plugins')));
      final before = y('settings');
      await drag('a', 'settings');
      expect(y('settings'), before);
      expect(y('a'), lessThan(y('settings')));
      // Reparenting preserves the two orders when the adaptive layout changes.
      tester.view.physicalSize = const Size(700, 600);
      await tester.pumpWidget(page(true));
      await tester.pumpAndSettle();
      double x(String id) =>
          tester.getTopLeft(find.byKey(ValueKey('navigation-$id'))).dx;
      expect(x('c'), lessThan(x('a')));
      expect(x('settings'), lessThan(x('plugins')));
      await drag('b', 'c');
      expect(x('b'), lessThan(x('c')));
      final account = tester.getRect(
        find.byKey(const ValueKey('account-entry')),
      );
      await drag('plugins', 'b');
      expect(x('plugins'), greaterThan(x('a')));
      expect(
        tester.getRect(find.byKey(const ValueKey('account-entry'))),
        account,
      );
      expect(tester.takeException(), isNull);
    },
  );
}
