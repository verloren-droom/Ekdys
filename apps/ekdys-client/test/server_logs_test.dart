import 'dart:async';

import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:ekdys_client/widgets/server/server_management_panel.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';
import 'support/server_connection.dart';
import 'support/widget_screenshots.dart';

void main() {
  ScreenshotTestBinding();

  testWidgets(
    'administrator pages, filters and confirms clearing matching logs',
    (tester) async {
      final runtime = TestServerRuntime()
        ..passwordOnly = true
        ..administrator = true;
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        managementClock: tester.binding.samplingClock.stopwatch,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(account.dispose);
      final s = ClientStrings.resolve(const Locale('zh'));
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      const channel = MethodChannel('app.ekdys/account');
      const events = [
        ('service', 'service-exit', 'failed', 'management_service_terminated'),
        ('service', 'restart', 'completed', null),
        ('management', 'publish-packages', 'completed', null),
        (
          'management',
          'registration.set-mail-sender',
          'rejected',
          'registration_mail_sender_unverified',
        ),
        ('management', 'network-policy.set', 'completed', null),
        ('management', 'configure-plugin', 'completed', null),
        ('management', 'announcement.create', 'completed', null),
        ('management', 'maintenance.save', 'completed', null),
        ('management', 'configure-plugin', 'partial', 'permission_denied'),
        ('management', 'open-storage', 'completed', null),
        ('service', 'start', 'completed', null),
        ('service', 'start', 'failed', 'management_spawn_failed'),
        ('supervisor', 'supervisor-start', 'completed', null),
        ('supervisor', 'supervisor-stop', 'completed', null),
      ];
      final date = DateTime(2026, 12, 18, 15, 42, 18, 731);
      var writes = 0;
      var revision = 1;
      var reads = 0;
      var limited = false;
      Completer<void>? delayRead;
      var invalid = false;
      var cleanupResult = 'logs-cleared';
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'workspace') {
          expect(call.arguments['request']['operation'], 'presence');
          return '{"status":"rejected","code":"account_presence_unavailable"}';
        }
        if (call.method == 'signInAdministrator') {
          return {
            'id': 'user:abcdef0123456789abcdef0123456789',
            'role': 'administrator',
            'status': {
              'state': 'stopped',
              'generation': 3,
              'plugins': null,
              'packageSelection': null,
              'resources': null,
            },
          };
        }
        if (call.method != 'manageAdministrator') return null;
        final action = call.arguments['action'];
        if (action == 'status') {
          return {
            'state': 'stopped',
            'serviceFailure': 'management_service_terminated',
            'generation': 3,
            'plugins': null,
            'packageSelection': {
              'application': {
                'name': 'dev.ekdys.chat-ts',
                'version': '0.1.1',
                'sha256': '01' * 32,
                'packageBytes': 12288,
              },
              'extension': null,
            },
            'resources': null,
          };
        }
        if (action case {
          'logs': {
            'before': final int? before,
            'revision': final int? previous,
            'filter': final Map filter,
          },
        }) {
          reads++;
          if (delayRead != null) await delayRead.future;
          if (limited) {
            return {
              'state': 'rejected',
              'code': 'management_rate_limited',
              'retryAfterMs': 12000,
            };
          }
          if (previous == revision) return {'state': 'logs-current'};
          final page = before == null ? 2 : 1;
          final rows = <Map<String, Object?>>[];
          for (final (i, (source, operation, result, code)) in events.indexed) {
            final level = switch (result) {
              'completed' => 'info',
              'failed' => 'error',
              _ => 'warn',
            };
            if (filter['level'] != null && level != filter['level']) continue;
            if (!(code ?? '').contains(filter['query'] as String)) continue;
            rows.add({
              'id': '$page.${events.length - i + revision - 1}',
              'action': operation,
              'result': result,
              'code': code,
              'source': source,
              'level': level,
              'generation': i < 2 ? 3 : 2,
              'at': date
                  .subtract(Duration(milliseconds: i * 183719))
                  .millisecondsSinceEpoch,
              if (invalid) 'extra': 'invalid',
            });
          }
          return {
            'state': 'logs',
            'revision': revision,
            'pollAfterMs': 1000,
            'page': rows.isEmpty ? 0 : page,
            'more': page > 1 && rows.isNotEmpty,
            'writeFailed': false,
            'entries': rows,
          };
        }
        if (action case {'review-log-cleanup': final Map filter}) {
          expect(filter['level'], 'error');
          return {
            'state': 'log-cleanup-review',
            'count': 4,
            'review': 'c' * 64,
          };
        }
        if (action case {'clear-logs': final Map clear}) {
          expect(clear['filter']['level'], 'error');
          expect(clear['review'], 'c' * 64);
          writes++;
          if (cleanupResult == 'partial') {
            return {
              'state': 'partial',
              'code': 'management_log_cleanup_unknown',
              'removed': 1,
            };
          }
          if (cleanupResult == 'rejected') {
            return {'state': 'rejected', 'code': 'management_log_changed'};
          }
          return {'state': 'logs-cleared', 'removed': 4};
        }
        throw StateError('unexpected action');
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await account.saveServer(runtime.origin, Uint8List.fromList([123, 125]));
      expect(await account.signIn(s.signInLabels), isTrue);
      await loadScreenshotFonts(tester);
      final root = GlobalKey();
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1080, 690);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      Future<void> showPage(ClientPage page) => tester.pumpWidget(
        RepaintBoundary(
          key: root,
          child: MaterialApp(
            debugShowCheckedModeBanner: false,
            theme: clientTheme(
              Brightness.dark,
              screenshotDirectory.isEmpty
                  ? ThemeDocument.standard
                  : ThemeDocument.read({
                      'name': 'Preview',
                      'fontFamily': 'Preview',
                    }),
            ),
            home: Scaffold(
              body: Column(
                children: [
                  PageHeader(
                    page: page,
                    strings: s,
                    onOpen: (_) {},
                    padding: const EdgeInsets.all(12),
                  ),
                  Expanded(
                    child: ServerManagementPanel(
                      key: ValueKey(page),
                      connection: account,
                      strings: s,
                      page: page,
                      onOpen: (_) {},
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await showPage(ClientPage.serverManagement);
      await tester.pumpAndSettle();
      expect(find.text(s.applicationServiceFailed), findsOneWidget);
      expect(find.text('management_service_terminated'), findsOneWidget);
      expect(find.text(s.applicationServiceRecovery), findsOneWidget);
      await captureWidgetScreenshot(tester, root, 'failure');
      await showPage(ClientPage.serverLogs);
      await tester.pumpAndSettle();
      Future<void> tap(Finder finder) async {
        await tester.tap(finder);
        await tester.pumpAndSettle();
      }

      expect(find.text(s.logCount(events.length)), findsOneWidget);
      expect(
        find.textContaining(s.serverLogAction('service-exit')),
        findsOneWidget,
      );
      await captureWidgetScreenshot(tester, root, 'desktop');
      await tap(find.text(s.logOlder));
      expect(find.textContaining('#1.14'), findsOneWidget);
      final historyReads = reads;
      await tester.pump(const Duration(seconds: 5));
      expect(reads, historyReads);
      await tap(find.text(s.logNewer));
      expect(find.textContaining('#2.14'), findsOneWidget);
      tester.view.physicalSize = const Size(390, 790);
      await tester.pumpAndSettle();
      await captureWidgetScreenshot(tester, root, 'mobile');
      await tester.drag(find.byType(ListView), const Offset(0, -220));
      await tester.pumpAndSettle();
      final pausedReads = reads;
      await tester.pump(const Duration(seconds: 5));
      expect(reads, pausedReads);
      await tap(find.byTooltip(s.logFollow));
      await tap(find.byTooltip(s.logPause));
      final manualPause = reads;
      await tester.pump(const Duration(seconds: 5));
      expect(reads, manualPause);
      await tap(find.byTooltip(s.logFollow));
      final liveReads = reads;
      var globalNotifications = 0;
      account.addListener(() {
        // Device presence has its own timer and legitimately owns the channel.
        if (!account.devices.syncing) globalNotifications++;
      });
      delayRead = Completer<void>();
      await tester.pump(const Duration(seconds: 2));
      await tester.pump(const Duration(seconds: 5));
      expect(reads, liveReads + 1);
      revision += 400;
      delayRead.complete();
      delayRead = null;
      await tester.pumpAndSettle();
      expect(find.textContaining('#2.414'), findsOneWidget);
      await tester.pump(const Duration(seconds: 1));
      await tester.pumpAndSettle();
      expect(reads, liveReads + 2);
      expect(find.textContaining('#2.414'), findsOneWidget);
      expect(globalNotifications, 0);
      limited = true;
      await tester.pump(const Duration(seconds: 2));
      await tester.pumpAndSettle();
      expect(find.text(s.logRateLimited), findsOneWidget);
      final blocked = reads;
      limited = false;
      await tester.pump(const Duration(seconds: 10));
      expect(reads, blocked);
      await tester.pump(const Duration(seconds: 2));
      await tester.pumpAndSettle();
      expect(find.text(s.logRateLimited), findsNothing);
      expect(reads, blocked + 1);
      expect(globalNotifications, 0);
      delayRead = Completer<void>();
      await tester.pump(const Duration(seconds: 5));
      expect(reads, blocked + 2);
      final foreground = account.management!.logs();
      expect(account.busy, isTrue);
      expect(reads, blocked + 2);
      delayRead.complete();
      delayRead = null;
      await tester.pumpAndSettle();
      expect((await foreground)?.revision, revision);
      expect(reads, blocked + 3);
      expect(account.busy, isFalse);
      await tap(find.byTooltip(s.logLevelAll));
      await tap(find.text(s.logLevelError).last);
      expect(find.text(s.logCount(2)), findsOneWidget);
      await tap(find.byTooltip(s.logCleanup));
      expect(find.textContaining(s.logCleanupPrompt(4)), findsOneWidget);
      await captureWidgetScreenshot(tester, root, 'cleanup');
      final confirming = reads;
      await tester.pump(const Duration(seconds: 5));
      expect(reads, confirming);
      await tap(find.text(s.cancel));
      expect(writes, 0);
      await tap(find.byTooltip(s.logCleanup));
      await tap(find.widgetWithText(FilledButton, s.logCleanup));
      expect(writes, 1);
      for (final (state, message) in [
        ('rejected', s.logChanged),
        ('partial', s.logCleanupUnknown),
      ]) {
        cleanupResult = state;
        await tap(find.byTooltip(s.logCleanup));
        await tap(find.widgetWithText(FilledButton, s.logCleanup));
        expect(find.text(message), findsOneWidget);
      }
      expect(writes, 3);
      await tester.enterText(find.byType(TextField), 'spawn_failed');
      final editing = reads;
      await tester.pump(const Duration(seconds: 5));
      expect(reads, editing);
      expect(
        tester
            .widget<IconButton>(
              find.widgetWithIcon(IconButton, Icons.delete_outline),
            )
            .onPressed,
        isNull,
      );
      await tap(find.byTooltip(s.logSearchShort));
      expect(find.text(s.logCount(1)), findsOneWidget);
      tester.view.physicalSize = const Size(280, 600);
      await tester.pumpAndSettle();
      invalid = true;
      revision++;
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      expect(find.text(s.logReconnecting), findsOneWidget);
      expect(find.text(s.logCount(1)), findsOneWidget);
      invalid = false;
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      expect(find.text(s.logReconnecting), findsNothing);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      final hidden = reads;
      await tester.pump(const Duration(seconds: 10));
      expect(reads, hidden);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump(const Duration(seconds: 1));
      expect(reads, hidden + 1);
      await tester.pumpWidget(const SizedBox.shrink());
      final disposed = reads;
      await tester.pump(const Duration(seconds: 5));
      expect(reads, disposed);
    },
  );
}
