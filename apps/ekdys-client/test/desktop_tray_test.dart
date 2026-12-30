import 'package:ekdys_client/plugin_package.dart';

import 'dart:async';
import 'dart:convert';

import 'package:ekdys_client/account/account_action.dart';
import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/bridge/registration_mail_template.dart';
import 'package:ekdys_client/desktop_tray.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/platform/system_notifications.dart';
import 'package:ekdys_client/shortcuts.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/widgets/account/account_announcements_panel.dart';
import 'package:ekdys_client/widgets/account/account_entry.dart';
import 'package:ekdys_client/widgets/account/account_panel.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:ekdys_client/widgets/server/announcement_surface.dart';
import 'package:ekdys_client/widgets/server/server_announcements.dart';
import 'package:ekdys_client/widgets/server/server_management_panel.dart';
import 'package:ekdys_client/widgets/settings/settings_row.dart';
import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';
import 'support/server_connection.dart';
import 'support/widget_screenshots.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  test(
    'a busy tray applies only the latest pending menu and drains before close',
    () async {
      const channel = MethodChannel('app.ekdys/desktop');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final calls = <MethodCall>[];
      final first = Completer<bool>();
      final last = Completer<bool>();
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add(call);
        if (call.method == 'dispose') return null;
        return calls.length == 1 ? first.future : last.future;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final tray = DesktopTray(beforeQuit: () async {}, onOpen: (_) {});
      final strings = ClientStrings.resolve(const Locale('en'));
      void update(int id) => tray.update(
        strings,
        keyboardPresent: false,
        entry: (owner: tray, generation: id, label: 'Plugin $id'),
      );
      for (var id = 0; id < 200; id++) {
        update(id);
      }
      await Future<void>.delayed(Duration.zero);
      expect(calls, hasLength(1));
      first.complete(true);
      await Future<void>.delayed(Duration.zero);
      expect(calls, hasLength(2));
      expect(
        (calls.last.arguments as Map)['entries'].single['label'],
        'Plugin 199',
      );
      update(200);
      final closed = tray.close();
      last.complete(true);
      await closed;
      expect(calls.map((call) => call.method), [
        'configure',
        'configure',
        'dispose',
      ]);
      expect(tray.available, isFalse);
    },
  );

  testWidgets(
    'navigation account menu uses the same current account action as tray',
    (tester) async {
      var actions = 0;
      var details = 0;
      for (final action in AccountAction.values) {
        final strings = ClientStrings.resolve(const Locale('en'));
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: AccountEntry(
                strings: strings,
                accountAction: action,
                onAccountAction: () => actions++,
                onUserDetails: () => details++,
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('account-entry')));
        await tester.pumpAndSettle();
        final item = find.byKey(ValueKey('account-${action.name}'));
        expect(
          find.descendant(of: item, matching: find.text(action.label(strings))),
          findsOneWidget,
        );
        final user = find.byKey(const ValueKey('account-user-details'));
        expect(
          user,
          action == AccountAction.signIn ? findsNothing : findsOneWidget,
        );
        if (action == AccountAction.signOut) {
          await tester.tap(user);
          await tester.pumpAndSettle();
          await tester.tap(find.byKey(const ValueKey('account-entry')));
          await tester.pumpAndSettle();
        }
        await tester.tap(item);
        await tester.pumpAndSettle();
      }
      expect(actions, 2);
      expect(details, 1);
    },
  );
  testWidgets('ordinary account details show only personal controls', (
    tester,
  ) async {
    final runtime = TestServerRuntime()..passwordOnly = true;
    final account = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    addTearDown(account.dispose);
    const id = 'user:1234567890abcdef1234567890abcdef';
    const channel = MethodChannel('app.ekdys/account');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'cancel') return null;
      expect(call.method, 'signIn');
      return {
        'id': id,
        'traffic': {'uploaded': 1, 'downloaded': 1, 'elapsedMicros': 1},
      };
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    await account.saveServer(runtime.origin, utf8.encode('{}'));
    expect(await account.signIn({}), isTrue);
    final strings = ClientStrings.resolve(const Locale('en'));
    var signedOut = false;
    var openedAnnouncements = false;
    var changingPassword = false;
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(360, 720);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    final customTheme = ThemeDocument.read({
      'name': 'Profile',
      'controls': {
        'buttons': {'foreground': '#087F5B', 'fontSize': 15},
        'accountProfile': {'signOutColor': '#BD1212'},
      },
      'dark': {
        'controls': {
          'accountProfile': {'signOutColor': '#FFB4AB'},
        },
      },
    });
    Future<void> showProfile(ThemeData theme) async {
      await tester.pumpWidget(
        MaterialApp(
          theme: theme,
          home: Scaffold(
            body: AccountPanel(
              connection: account,
              owner: id,
              strings: strings,
              onSignOut: () => signedOut = true,
              onAnnouncements: () => openedAnnouncements = true,
              onChangePassword: () => changingPassword = true,
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
    }

    final label = find.text(strings.signOut);
    Color? labelColor() =>
        DefaultTextStyle.of(tester.element(label)).style.color;

    for (final brightness in Brightness.values) {
      final theme = clientTheme(brightness);
      await showProfile(theme);
      expect(labelColor(), theme.colorScheme.error);
    }
    await showProfile(clientTheme(Brightness.dark, customTheme));
    expect(labelColor(), const Color(0xffffb4ab));
    await showProfile(clientTheme(Brightness.light, customTheme));
    expect(labelColor(), const Color(0xffbd1212));

    expect(find.byType(AlertDialog), findsNothing);
    await tester.tap(
      find.byKey(const ValueKey('account-details-change-password')),
    );
    expect(changingPassword, isTrue);
    expect(find.text(id), findsOneWidget);
    expect(find.text(strings.accountOrdinaryRole), findsOneWidget);
    expect(find.byKey(const ValueKey('account-check-session')), findsOneWidget);
    expect(
      find.byKey(const ValueKey('account-server-management')),
      findsNothing,
    );
    expect(find.text('Restart server'), findsNothing);
    expect(find.text(strings.applicationServiceRunning), findsNothing);
    expect(find.text(strings.createAnnouncementRule), findsNothing);
    final announcements = find.byKey(const ValueKey('account-announcements'));
    await tester.ensureVisible(announcements);
    await tester.pumpAndSettle();
    expect(announcements.hitTestable(), findsOneWidget);
    await tester.tap(announcements);
    expect(openedAnnouncements, isTrue);
    final logout = find.byKey(const ValueKey('account-details-sign-out'));
    expect(tester.getSize(logout).width, 328);
    expect(tester.getSize(logout).height, greaterThanOrEqualTo(56));
    expect(tester.getRect(logout).bottom, 704);
    tester.view.physicalSize = const Size(360, 420);
    await tester.pumpAndSettle();
    expect(tester.getRect(logout).bottom, 404);
    expect(logout.hitTestable(), findsOneWidget);
    await tester.tap(logout);
    await tester.pumpAndSettle();
    expect(signedOut, isTrue);
    await tester.pumpWidget(const SizedBox());
    await account.close();
  });
  testWidgets(
    'verified administrator opens plugin operations from user details',
    (tester) async {
      final runtime = _ServerUpdateRuntime()
        ..passwordOnly = true
        ..administrator = true;
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: TestServerPreferences(),
      );
      addTearDown(account.dispose);
      const channel = MethodChannel('app.ekdys/account');
      const id = 'user:1234567890abcdef1234567890abcdef';
      const plugin = 'dev.test.application';
      const extension = 'dev.test.extension';
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final strings = ClientStrings.resolve(const Locale('en'));
      var rules = <Map<String, Object?>>[];
      var approvalRequired = true;
      var mailDomains = <String>[];
      var pendingRegistration = true;
      const defaultMail = {'subject': 'Welcome', 'body': 'Enter {{code}}.'};
      var mailRevision = 0;
      var loseMailReceipt = false;
      Map<String, Object?>? customMail;
      Map<String, Object?> mailTemplateReceipt() => {
        'state': 'mail-template',
        'revision': mailRevision,
        'custom': customMail != null,
        'template': customMail ?? defaultMail,
        'default': defaultMail,
      };
      var permissionWrites = 0;
      Completer<void>? permissionReview;
      Completer<void>? permissionApply;
      var cacheReleases = 0;
      var dataDeletes = 0;
      var senderMailbox = "old@example.test";
      var senderRevision = 1;
      var registrationListReads = 0;
      var failPluginSettings = true;
      var directoryBusy = true;
      var removals = 0;
      var retractMinutes = 5;
      var sizeLimit = 4608;
      var batchLimit = 4;
      var muteWrites = 0;
      var muted = false;
      final requestId = 'c' * 32;
      final enabledId = 'user:${'a' * 32}';
      final disabledId = 'user:${'b' * 32}';
      var restarted = false;
      var statusQueries = 0;
      final publicationDigest = 'bc' * 32;
      var published = false;
      var bindingOnly = false;
      Map<String, Object?>? maintenancePlan;
      var stopped = false;
      Map<String, Object> package(String name, String sha256) => {
        'name': name,
        'version': '0.1.1',
        'sha256': sha256,
        'packageBytes': 12288,
      };
      final applicationPackage = {
        ...package(plugin, '01' * 32),
        'author': 'Example Team',
        'description': 'Sample server application',
        'repository': _ServerUpdateRuntime.repository,
      };
      final updatedApplication = package(plugin, '03' * 32);
      final extensionPackage = package(extension, '02' * 32);
      final beforeBinding = {'sha256': 'ab' * 32, 'action': 'chat'};
      final afterBinding = {'sha256': 'cd' * 32, 'action': 'chat'};
      Map<String, Object?> status(int generation) => {
        'state': stopped ? 'stopped' : 'ready',
        'generation': generation,
        'plugins': stopped
            ? null
            : {
                'application': {
                  'id': plugin,
                  'state': 'enabled',
                  'administration': true,
                },
                'execution': {'count': 5, 'total_us': 10000, 'max_us': 6200},
                'rejected': 1,
                if (!published)
                  'extension': {'id': extension, 'state': 'disabled'},
              },
        'packageSelection': {
          'application': published ? updatedApplication : applicationPackage,
          'extension': published ? null : extensionPackage,
          'accountPlugin': published ? afterBinding : beforeBinding,
        },
        'resources': stopped
            ? null
            : {'residentBytes': 32 * 1024 * 1024, 'cpuBasisPoints': 210},
        'announcements': true,
        'maintenancePending': maintenancePlan != null,
        'registrationApprovals': true,
        'accountMailbox': 'admin@example.test',
        'userDirectory': true,
        if (!published) 'packagePublication': publicationDigest,
        if (!published)
          'packageTarget': {
            'application': bindingOnly
                ? applicationPackage
                : updatedApplication,
            'extension': bindingOnly ? extensionPackage : null,
            'accountPlugin': afterBinding,
          },
      };
      messenger.setMockMethodCallHandler(channel, (call) async {
        switch (call.method) {
          case 'signInAdministrator':
          case 'resumeAdministrator':
            return {'id': id, 'role': 'administrator', 'status': status(1)};
          case 'workspace':
            expect(call.arguments['request']['operation'], 'presence');
            return jsonEncode({
              'status': 'rejected',
              'code': 'account_presence_unavailable',
            });
          case 'manageAdministrator':
            expect(
              call.arguments.keys,
              unorderedEquals(['connectionSha256', 'publicProfile', 'action']),
            );
            final requested = call.arguments['action'];
            if (requested == 'status') {
              statusQueries++;
              return status(published && !stopped ? 3 : (restarted ? 2 : 1));
            }
            if (requested case {'logs': final Map filters}) {
              expect(filters, {
                'before': null,
                'revision': null,
                'filter': {
                  'level': null,
                  'query': '',
                  'from': null,
                  'until': null,
                },
              });
              return {
                'state': 'logs',
                'revision': 1,
                'pollAfterMs': 1000,
                'more': false,
                'writeFailed': false,
                'page': 1,
                'entries': [
                  {
                    'id': '1.1',
                    'level': 'info',
                    'source': 'service',
                    'at': 1795431167000,
                    'action': 'restart',
                    'generation': 2,
                    'result': 'completed',
                    'code': null,
                  },
                ],
              };
            }
            if (requested == 'restart') {
              restarted = true;
              return status(2);
            }
            if (requested == 'stop') {
              expect(stopped, isFalse);
              stopped = true;
              return status(2);
            }
            if (requested == 'start') {
              expect(stopped && published, isTrue);
              stopped = false;
              return status(3);
            }
            if (requested is Map && requested.containsKey('publish-packages')) {
              expect(stopped, isFalse);
              stopped = true;
              expect(published, isFalse);
              expect(requested['publish-packages'], List.filled(32, 0xbc));
              published = true;
              return {'state': 'published', 'configurationHash': 'a' * 64};
            }
            if (requested is Map && requested['maintenance'] is Map) {
              final command = requested['maintenance'] as Map;
              switch (command['operation']) {
                case 'save':
                  expect(command['generation'], 2);
                  expect(command['previous'], isNull);
                  expect(command['action'], {
                    'publish-packages': List.filled(32, 0xbc),
                  });
                  expect(published, isFalse);
                  maintenancePlan = {
                    'id': '9' * 32,
                    'generation': 2,
                    'action': command['action'],
                    'notice': command['notice'],
                    'due': 1795431167000,
                    'confirmed': 0,
                    'recipients': 1,
                  };
                case 'cancel':
                  expect(command['id'], maintenancePlan?['id']);
                  maintenancePlan = null;
                case 'list':
                  break;
                default:
                  throw StateError('Unexpected operation plan command');
              }
              return {'state': 'listed', 'plan': maintenancePlan, 'last': null};
            }
            if (requested is Map && requested['plugin-storage'] is Map) {
              final storage = requested['plugin-storage'] as Map;
              expect(storage['target'], {
                'role': 'application',
                'sha256': applicationPackage['sha256'],
                'generation': 2,
              });
              switch (storage['operation']) {
                case 'inspect':
                  expect(storage.containsKey('revision'), isFalse);
                case 'clear-cache':
                  expect(storage.containsKey('revision'), isFalse);
                  cacheReleases++;
                case 'delete-data':
                  expect(storage['revision'], '23');
                  dataDeletes++;
                default:
                  throw StateError('Unexpected storage operation');
              }
              return {
                'state': 'storage',
                'dataBytes': dataDeletes == 0 ? 4096 : 0,
                'dataRevision': dataDeletes == 0 ? '23' : null,
                'cacheBytes': 0,
                'canClearCache': true,
              };
            }
            if (requested is Map && requested.containsKey('review-plugin')) {
              expect(requested['review-plugin'], {
                'role': 'application',
                'sha256': applicationPackage['sha256'],
                'generation': 2,
              });
              await permissionReview?.future;
              return {
                'state': 'reviewed',
                'review': 'a' * 64,
                'plugin': {
                  'id': plugin,
                  'sha256': applicationPackage['sha256'],
                  'enabled': true,
                  'generation': 9,
                  'lifetimeSeconds': 900,
                  'permissions': [
                    for (final capability in [
                      'host.app.handle',
                      'host.storage.read',
                    ])
                      {
                        'capability': capability,
                        'scope': 'self',
                        'purpose': 'Plugin purpose',
                        'required': capability == 'host.app.handle',
                      },
                  ],
                  'granted': ['host.app.handle'],
                },
              };
            }
            if (requested is Map && requested.containsKey('configure-plugin')) {
              permissionWrites++;
              final change = requested['configure-plugin'];
              expect(change['review'], 'a' * 64);
              expect(change['permissions'], [
                'host.app.handle',
                'host.storage.read',
              ]);
              await permissionApply?.future;
              return {
                'state': 'partial',
                'code': 'policy_denied',
                'completed': 1,
                'action': 'approve-storage-read',
              };
            }
            if (requested is Map && requested['profile-moderation'] is Map) {
              if (requested['profile-moderation']['operation'] == 'pending') {
                return {'submissions': <String>[]};
              }
              return {
                'scope': 'a' * 64,
                'revision': 0,
                'avatar_review': false,
                'nickname_filter': true,
                'words': <String>[],
              };
            }
            if (requested is Map && requested['users'] is Map) {
              final query = requested['users']['query'];
              return {
                'state': 'listed',
                'next': null,
                'users': [
                  if (query == null || query == 'known@example.test')
                    {'id': enabledId, 'enabled': true},
                  if (query == null) {'id': disabledId, 'enabled': false},
                ],
              };
            }
            if (call.arguments['action']['registration']
                case final Map registration) {
              switch (registration['operation']) {
                case 'set-mail-sender':
                  expect(registration['revision'], senderRevision);
                  final sender = registration['sender'] as Map;
                  expect(sender['authorization'], 'synthetic-auth');
                  senderMailbox = sender['mailbox'] as String;
                  senderRevision++;
                  continue senderResponse;
                senderResponse:
                case 'get-mail-sender':
                  return {
                    'state': 'mail-sender',
                    'revision': senderRevision,
                    'mailbox': senderMailbox,
                    'mode': 'implicitTlsLogin',
                    'configured': senderRevision > 1,
                  };
                case 'get-mail-template':
                  return mailTemplateReceipt();
                case 'set-mail-template':
                  if (registration['revision'] != mailRevision) {
                    return {
                      'state': 'rejected',
                      'code': 'registration_mail_template_changed',
                    };
                  }
                  customMail = (registration['template'] as Map?)?.cast();
                  mailRevision++;
                  if (loseMailReceipt) {
                    loseMailReceipt = false;
                    throw PlatformException(code: 'account_management_unknown');
                  }
                  return mailTemplateReceipt();
                case 'get-mail-domains':
                  return {'state': 'mail-domains', 'domains': mailDomains};
                case 'set-mail-domains':
                  final domains = (registration['domains'] as List)
                      .cast<String>();
                  mailDomains = [
                    for (final domain in domains) domain.toLowerCase(),
                  ]..sort();
                  return {'state': 'mail-domains', 'domains': mailDomains};
                case 'get-policy':
                  return {'state': 'configured', 'required': approvalRequired};
                case 'list':
                  expect(registration['after'], isNull);
                  registrationListReads++;
                  return {
                    'state': 'listed',
                    'required': approvalRequired,
                    'next': null,
                    'applications': [
                      if (pendingRegistration)
                        {
                          'id': requestId,
                          'mailbox': 'review@example.test',
                          'platform': 'macos',
                          'submitted': 1795431167,
                        },
                    ],
                  };
                case 'require':
                  approvalRequired = registration['required'] as bool;
                  return {'state': 'configured', 'required': approvalRequired};
                case 'decide':
                  expect(registration, {
                    'operation': 'decide',
                    'id': requestId,
                    'approved': true,
                  });
                  pendingRegistration = false;
                  return {
                    'state': 'decided',
                    'id': requestId,
                    'approved': true,
                  };
                default:
                  throw StateError('Unexpected registration operation');
              }
            }
            if (call.arguments['action']['announcement']
                case final Map notice) {
              switch (notice['operation']) {
                case 'create':
                  expect(notice, {
                    'operation': 'create',
                    'style': 'toast',
                    'title': 'Service update',
                    'text': 'Test server notice',
                    'trigger': 'first_connection',
                    'at': null,
                    'recipients': [enabledId],
                  });
                  rules = [
                    {
                      'id': 'a' * 32,
                      'style': 'toast',
                      'trigger': 'first_connection',
                      'at': null,
                      'preview': 'Test server',
                      'title': 'Service update',
                      'recipientCount': 1,
                    },
                  ];
                  return {'state': 'created', 'id': 'a' * 32};
                case 'list':
                  return {'state': 'listed', 'rules': rules};
                case 'remove':
                  expect(notice['id'], 'a' * 32);
                  rules = [];
                  return {'state': 'removed', 'id': 'a' * 32};
                default:
                  throw StateError('Unexpected announcement operation');
              }
            }
            final action = call.arguments['action']['plugin'] as Map;
            expect(action['plugin'], plugin);
            if (failPluginSettings &&
                action['value'] == '{"operation":"describe","locale":"en"}') {
              failPluginSettings = false;
              throw PlatformException(code: 'account_connection_failed');
            }
            if (directoryBusy && action['value'] == '{"operation":"browse"}') {
              directoryBusy = false;
              return {'state': 'rejected', 'code': 'user_directory_busy'};
            }
            switch (action['value']) {
              case '{"operation":"set_window","value":"12"}':
                retractMinutes = 12;
              case '{"operation":"set_limit","value":"1024"}':
                sizeLimit = 1024;
              case '{"operation":"set_batch","value":"3"}':
                batchLimit = 3;
              case '{"operation":"mute","value":"sample-entry"}':
                muted = true;
                muteWrites++;
              case '{"operation":"unmute","value":"sample-entry"}':
                muted = false;
                muteWrites++;
            }
            return {
              'status': 'read',
              'value': switch (action['value']) {
                '{"operation":"describe","locale":"en"}' => '{"title":"Sample administration","operations":[{"id":"policy","label":"View policy"},{"id":"browse","label":"Directory","search":{"label":"Search account IDs"},"rowStatus":{"read":"mute_states","label":"Muted"}},{"id":"groups","label":"Groups","search":{"label":"Search group IDs","keyPrefix":"group:"}},{"id":"group_detail","label":"View group","field":"ID","detail":true},{"id":"remove","label":"Remove entry","field":"ID","confirm":true},{"id":"window","label":"Retraction policy"},{"id":"set_window","label":"Edit window","field":"Minutes","setting":"retractMinutes"},{"id":"attachment_options","label":"Attachment settings"},{"id":"set_formats","label":"Edit formats","field":"Formats","setting":"formats"},{"id":"set_limit","label":"Edit size limit","field":"Bytes","setting":"maxBytes"},{"id":"set_batch","label":"Batch limit","field":"Files","setting":"maxCount"},{"id":"mute","label":"Mute messages","icon":"volumeOff","field":"ID","toggleOff":{"id":"unmute","label":"Unmute messages","icon":"volumeOn"}}],"sections":[{"label":"Rules","icon":"filter","actions":["policy"],"rows":[]},{"label":"Members","icon":"people","actions":["browse"],"rows":["remove","mute"]},{"label":"Group list","icon":"groups","actions":["groups"],"rows":["group_detail"]},{"label":"Message rules","icon":"timer","actions":["window","set_window"],"rows":[]},{"label":"Attachments","icon":"attachments","actions":["attachment_options","set_formats","set_limit","set_batch"],"rows":[]}],"labels":{"status":"Status","updated":"Updated"}}',
                '{"operation":"policy"}' => '{"entries":[]}',
                '{"operation":"window"}' =>
                  '{"retractMinutes":$retractMinutes}',
                '{"operation":"attachment_options"}' =>
                  '{"formats":"png,txt","maxBytes":$sizeLimit,"maxCount":$batchLimit}',
                '{"operation":"set_window","value":"12"}' ||
                '{"operation":"set_limit","value":"1024"}' ||
                '{"operation":"set_batch","value":"3"}' =>
                  '{"status":"updated"}',
                '{"operation":"mute","value":"sample-entry"}' ||
                '{"operation":"unmute","value":"sample-entry"}' =>
                  '{"status":"updated"}',
                '{"operation":"mute_states"}' =>
                  muted ? '{"active":["sample-entry"]}' : '{"active":[]}',
                '{"operation":"browse"}' => jsonEncode({
                  'entries': [
                    if (removals == 0) 'sample-entry',
                    'other-entry',
                    for (var i = 1; i <= 63; i++)
                      'user:${i.toRadixString(16).padLeft(32, '0')}',
                  ],
                }),
                '{"operation":"groups"}' =>
                  '{"entries":["first-group"],"nextAfter":"first-group"}',
                '{"operation":"groups","value":"first-group"}' =>
                  '{"entries":["last-group"],"nextAfter":null}',
                '{"operation":"groups","query":"ab"}' =>
                  '{"entries":["last-group"],"nextAfter":null}',
                '{"operation":"group_detail","value":"last-group"}' =>
                  jsonEncode({
                    'name': 'Test group',
                    'members': [
                      for (var i = 1; i <= 16; i++)
                        {
                          'id': 'group-member-$i',
                          'role': i == 1 ? 'Owner' : 'Member',
                        },
                    ],
                  }),
                '{"operation":"remove","value":"sample-entry"}'
                    when ++removals == 1 =>
                  '{"status":"updated"}',
                _ => throw StateError('Unexpected plugin operation'),
              },
            };
          case 'signOut':
            expect(call.arguments['connectionSha256'], runtime.digest);
            return null;
          case 'cancel':
            return null;
          default:
            throw StateError(call.method);
        }
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await account.saveServer(runtime.origin, Uint8List.fromList([123, 125]));
      expect(await account.signIn(strings.signInLabels), isTrue);
      await account.close();
      expect(await account.restoreAccount(strings.signInLabels), isTrue);
      var page = ClientPage.account;
      final screenshot = GlobalKey();
      await loadScreenshotFonts(tester);
      await tester.pumpWidget(
        RepaintBoundary(
          key: screenshot,
          child: MaterialApp(
            debugShowCheckedModeBanner: false,
            theme: screenshotDirectory.isEmpty
                ? null
                : ThemeData(fontFamily: 'Preview'),
            home: StatefulBuilder(
              builder: (context, setState) {
                void open(ClientPage next) => setState(() => page = next);
                return Scaffold(
                  body: Column(
                    children: [
                      PageHeader(
                        page: page,
                        strings: strings,
                        onOpen: open,
                        padding: const EdgeInsets.all(12),
                      ),
                      Expanded(
                        child: page.requiresAdministrator
                            ? ServerManagementPanel(
                                key: ValueKey(page.panelPage),
                                connection: account,
                                strings: strings,
                                page: page,
                                onOpen: open,
                              )
                            : AccountPanel(
                                connection: account,
                                owner: id,
                                strings: strings,
                                onSignOut: () {},
                                onServerManagement: () =>
                                    open(ClientPage.serverManagement),
                              ),
                      ),
                    ],
                  ),
                );
              },
            ),
          ),
        ),
      );
      expect(find.text(strings.applicationServiceRunning), findsNothing);
      final name = find.byKey(const ValueKey('administrator-name'));
      expect(
        tester.widget<Text>(name).style?.color,
        Theme.of(tester.element(name)).colorScheme.error,
      );
      expect(
        find.byKey(const ValueKey('account-change-nickname')),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('account-change-avatar')), findsNothing);
      expect(await account.setNickname('Sample'), isFalse);
      expect(await account.setAvatar(Uint8List(0)), isNull);
      expect(statusQueries, 0);
      expect(account.mailbox, 'admin@example.test');
      expect(
        find.byKey(const ValueKey('account-profile-mailbox')),
        findsOneWidget,
      );
      final management = find.byKey(
        const ValueKey('account-server-management'),
      );
      await tester.ensureVisible(management);
      await tester.pumpAndSettle();
      await tester.tap(management);
      await tester.pumpAndSettle();
      expect(find.text(strings.applicationServiceRunning), findsOneWidget);
      expect(statusQueries, 1);
      expect(find.text(strings.builtInServerServices), findsOneWidget);
      expect(find.byType(AlertDialog), findsNothing);
      expect(find.text('32.0 MiB'), findsOneWidget);
      expect(find.text('2.1%'), findsOneWidget);
      expect(find.textContaining('6.20 ms'), findsOneWidget);
      expect(find.textContaining('2.00 ms'), findsOneWidget);
      Future<void> tap(Finder target) async {
        await tester.ensureVisible(target);
        await tester.pumpAndSettle();
        await tester.tap(target);
        await tester.pumpAndSettle();
      }

      Future<void> openPage(ClientPage destination) async {
        await tap(find.byKey(ValueKey('open-${destination.name}')));
        expect(page, destination);
        expect(find.byKey(const ValueKey('page-title')), findsOneWidget);
        expect(
          tester.widget<Text>(find.byKey(const ValueKey('page-title'))).data,
          destination.label(strings),
        );
        expect(find.byType(AlertDialog), findsNothing);
      }

      Future<void> goBack(ClientPage expectedParent) async {
        await tap(find.byKey(ValueKey('breadcrumb-${expectedParent.name}')));
        expect(page, expectedParent);
        expect(find.byKey(const ValueKey('page-title')), findsOneWidget);
        expect(
          tester.widget<Text>(find.byKey(const ValueKey('page-title'))).data,
          expectedParent.label(strings),
        );
      }

      Future<void> confirm(String label) async {
        await tap(find.text(label));
        final dialog = find.byType(AlertDialog);
        expect(dialog, findsOneWidget);
        await tap(
          find.descendant(
            of: dialog,
            matching: find.widgetWithText(FilledButton, label),
          ),
        );
      }

      await tap(find.text(strings.restartApplicationService));
      expect(restarted, isFalse);
      expect(
        find.text(strings.serverServiceInterruptsConnections),
        findsOneWidget,
      );
      await tap(find.text(strings.cancel));
      expect(restarted, isFalse);
      await confirm(strings.restartApplicationService);
      expect(restarted, isTrue);
      expect(find.text(strings.applicationServiceRestarted), findsOneWidget);
      await openPage(ClientPage.serverLogs);
      expect(
        find.textContaining(strings.serverLogResult('completed')),
        findsOneWidget,
      );
      expect(find.textContaining(strings.logGeneration(2)), findsOneWidget);
      await goBack(ClientPage.serverManagement);
      await openPage(ClientPage.serverUsers);
      expect(find.text(strings.refreshServerUsers), findsOneWidget);
      expect(find.text(disabledId), findsOneWidget);
      expect(find.text(strings.serverUserDisabled), findsOneWidget);
      final userSearch = find.byKey(const ValueKey('search-server-users'));
      await tester.enterText(userSearch, 'known@example.test');
      await tap(find.byTooltip(strings.searchServerUsers));
      expect(find.text(enabledId), findsOneWidget);
      expect(find.text(disabledId), findsNothing);
      await tester.enterText(userSearch, 'unknown@example.test');
      await tap(find.byTooltip(strings.searchServerUsers));
      expect(find.text(strings.noMatchingUsers), findsOneWidget);
      await goBack(ClientPage.serverManagement);
      await openPage(ClientPage.serverAnnouncements);
      await tap(find.text(strings.createAnnouncementRule));
      await tap(find.text(strings.announcementToast));
      await tap(find.text(strings.announcementFirstConnection));
      await tap(find.text(strings.announcementSelectedUsers));
      expect(find.text(strings.refreshServerUsers), findsOneWidget);
      await tap(find.text(enabledId));
      final title = find.byKey(const ValueKey('announcement-title'));
      await tester.ensureVisible(title);
      final longTitle = 'A' * 65;
      await tester.enterText(title, longTitle);
      await tester.pump();
      expect(
        tester
            .widget<EditableText>(
              find.descendant(of: title, matching: find.byType(EditableText)),
            )
            .controller
            .text,
        longTitle,
      );
      await tester.enterText(title, 'Service update');
      final message = find.byKey(const ValueKey('announcement-content'));
      await tester.ensureVisible(message);
      await tester.enterText(message, 'Test server notice');
      await tester.pumpAndSettle();
      expect(find.text(strings.announcementPreview), findsOneWidget);
      await tap(find.text(strings.announcementPublish));
      expect(find.text(strings.announcementRuleCreated), findsOneWidget);
      expect(find.byType(AlertDialog), findsNothing);
      expect(account.id, id);
      await tester.tap(find.text(strings.listAnnouncementRules));
      await tester.pumpAndSettle();
      expect(find.text('Service update'), findsOneWidget);
      await tester.tap(find.byTooltip(strings.removeAnnouncementRule));
      await tester.pumpAndSettle();
      expect(find.text(strings.announcementRulesEmpty), findsOneWidget);
      await goBack(ClientPage.serverManagement);
      await openPage(ClientPage.serverPlugins);
      expect(find.text(plugin), findsOneWidget);
      expect(find.text(extension), findsOneWidget);
      final search = find.byKey(const ValueKey('search-server-plugins'));
      await tester.enterText(search, 'example team');
      await tester.pumpAndSettle();
      expect(find.text(plugin), findsOneWidget);
      expect(find.text(extension), findsNothing);
      await tester.enterText(search, 'extension');
      await tester.pumpAndSettle();
      expect(find.text(plugin), findsNothing);
      expect(find.text(extension), findsOneWidget);
      await tester.enterText(search, '');
      await tester.pumpAndSettle();
      Future<void> pluginAction(String label) async {
        await tap(find.byKey(const ValueKey('server-plugin-menu-application')));
        await tap(find.text(label));
      }

      await pluginAction(strings.pluginAbout);
      await tap(find.text(strings.serverPluginClientBinding));
      expect(find.text('ab' * 32), findsOneWidget);
      expect(find.text(strings.pluginAuthor), findsOneWidget);
      expect(find.text('Example Team'), findsOneWidget);
      expect(find.text('Sample server application'), findsOneWidget);
      expect(find.text('01' * 32), findsNothing);
      await tap(find.text('SHA-256'));
      expect(find.text('01' * 32), findsOneWidget);
      await tap(find.byKey(const ValueKey('plugin-about-close')));
      await pluginAction(strings.pluginStorage);
      final labelX = tester
          .getTopLeft(find.text(strings.pluginStorageTotal))
          .dx;
      for (final label in [
        strings.pluginStoragePackage,
        strings.pluginStorageData,
        strings.pluginCache,
      ]) {
        expect(tester.getTopLeft(find.text(label)).dx, labelX);
      }
      expect(find.text('16 KiB'), findsOneWidget);
      expect(find.text('12 KiB'), findsOneWidget);
      expect(find.text('4 KiB'), findsOneWidget);
      final delete = find.byKey(const ValueKey('clear-plugin-data'));
      final confirmDelete = find.byKey(
        const ValueKey('confirm-plugin-storage-clear'),
      );
      await tap(delete);
      expect(confirmDelete, findsOneWidget);
      await tap(find.text(strings.cancel));
      expect(dataDeletes, 0);
      await tap(find.byKey(const ValueKey('clear-plugin-cache')));
      expect(confirmDelete, findsNothing);
      expect(cacheReleases, 1);
      expect(dataDeletes, 0);
      expect(find.text('4 KiB'), findsOneWidget);
      await tap(delete);
      await tap(confirmDelete);
      expect(dataDeletes, 1);
      expect(find.text('12 KiB'), findsNWidgets(2));
      await tap(find.byKey(const ValueKey('plugin-details-close')));
      await pluginAction(strings.checkUpdates);
      expect(
        find.text(strings.serverPluginUpdateReady('0.1.1')),
        findsOneWidget,
      );
      expect(
        find.text(strings.pluginUpdateVersion('0.1.2', 'plugin-chat-v0.1.2')),
        findsOneWidget,
      );
      expect(find.text('SHA-256  ${'04' * 32}'), findsOneWidget);
      expect(runtime.updateChecks, 1);
      expect(find.text(strings.serverPluginCheckUpdate), findsOneWidget);
      await tap(find.text(strings.close));

      Future<void> permissions() async {
        await tap(find.byKey(const ValueKey('server-plugin-menu-application')));
        await tap(find.text(strings.permission));
      }

      final blockedReview = permissionReview = Completer<void>();
      await tap(find.byKey(const ValueKey('server-plugin-menu-application')));
      await tester.tap(find.text(strings.permission));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 350));
      final startupProgress = find.byKey(
        const ValueKey('server-plugin-startup-progress-application'),
      );
      expect(startupProgress, findsOneWidget);
      expect(find.text('Checking plugin permissions'), findsOneWidget);
      await captureWidgetScreenshot(tester, screenshot, 'server-plugin-review');
      final desktopSize = tester.view.physicalSize;
      final devicePixelRatio = tester.view.devicePixelRatio;
      tester.view.physicalSize = Size(360, 640) * devicePixelRatio;
      await tester.pump(const Duration(milliseconds: 200));
      expect(startupProgress.hitTestable(), findsOneWidget);
      expect(tester.takeException(), isNull);
      await captureWidgetScreenshot(
        tester,
        screenshot,
        'server-plugin-review-narrow',
      );
      tester.view.physicalSize = desktopSize;
      await tester.pump();
      blockedReview.complete();
      await tester.pumpAndSettle();
      expect(
        tester
            .widget<CheckboxListTile>(
              find.byKey(const ValueKey('permission-host.app.handle')),
            )
            .value,
        true,
      );
      expect(
        tester
            .widget<CheckboxListTile>(
              find.byKey(const ValueKey('permission-host.storage.read')),
            )
            .value,
        false,
      );
      expect(find.textContaining('Plugin purpose'), findsNothing);
      await tap(find.byKey(const ValueKey('permissions-select-all')));
      await tap(find.byKey(const ValueKey('deny-session')));
      expect(permissionWrites, 0);
      await permissions();
      await tap(find.byKey(const ValueKey('permissions-clear-all')));
      expect(
        tester
            .widget<FilledButton>(find.byKey(const ValueKey('allow-session')))
            .onPressed,
        isNull,
      );
      await tap(find.byKey(const ValueKey('permissions-select-all')));
      final blockedApply = permissionApply = Completer<void>();
      await tester.tap(find.byKey(const ValueKey('allow-session')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 350));
      expect(permissionWrites, 1);
      expect(startupProgress, findsOneWidget);
      expect(find.text('Starting the plugin'), findsOneWidget);
      expect(find.byType(AlertDialog), findsNothing);
      await captureWidgetScreenshot(
        tester,
        screenshot,
        'server-plugin-starting',
      );
      tester.view.physicalSize = Size(360, 640) * devicePixelRatio;
      await tester.pump(const Duration(milliseconds: 200));
      expect(startupProgress.hitTestable(), findsOneWidget);
      await captureWidgetScreenshot(
        tester,
        screenshot,
        'server-plugin-starting-narrow',
      );
      tester.view.physicalSize = desktopSize;
      await tester.pump();
      blockedApply.complete();
      await tester.pumpAndSettle();
      expect(startupProgress, findsNothing);
      expect(find.textContaining('policy_denied'), findsOneWidget);
      await tap(find.text(strings.close));
      expect(account.id, id);
      await tap(find.byKey(const ValueKey('server-plugin-menu-application')));
      await tap(find.text(strings.pluginSettings));
      expect(find.text(strings.accountManagementFailed), findsOneWidget);
      expect(account.id, id);
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      await tap(find.text(strings.retryManagement));
      expect(find.byType(AlertDialog), findsNothing);
      expect(find.text('Sample administration'), findsOneWidget);
      expect(find.text('View policy'), findsOneWidget);
      expect(find.text(strings.emptyManagementList), findsOneWidget);
      await tap(find.text('Message rules'));
      await tap(find.byTooltip('Edit window'));
      expect(
        tester.widget<TextField>(find.byType(TextField)).controller?.text,
        '5',
      );
      await tester.enterText(find.byType(TextField), '12');
      await tap(find.byType(FilledButton));
      expect(find.text('12'), findsOneWidget);
      expect(find.text('Updated'), findsNothing);
      await tap(find.text('Attachments'));
      expect(find.text('png,txt'), findsOneWidget);
      expect(find.text('4608'), findsOneWidget);
      await tap(find.byTooltip('Edit size limit'));
      expect(
        tester.widget<TextField>(find.byType(TextField)).controller?.text,
        '4608',
      );
      await tester.enterText(find.byType(TextField), '1024');
      await tap(find.byType(FilledButton));
      expect(find.text('1024'), findsOneWidget);
      expect(find.text('png,txt'), findsOneWidget);
      await tap(find.byTooltip('Batch limit'));
      expect(
        tester.widget<TextField>(find.byType(TextField)).controller?.text,
        '4',
      );
      await tester.enterText(find.byType(TextField), '3');
      await tap(find.byType(FilledButton));
      expect(find.text('3'), findsOneWidget);
      await captureWidgetScreenshot(
        tester,
        screenshot,
        'chat-attachment-server-settings',
      );

      await tap(find.text('Members'));
      expect(find.text(strings.serverUsersBusy), findsOneWidget);
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      await tap(find.text(strings.retryManagement));
      expect(find.text(strings.serverUsersBusy), findsNothing);
      expect(find.text('Muted users'), findsNothing);
      final memberSearch = find.byKey(const ValueKey('search-plugin-browse'));
      await tester.enterText(memberSearch, 'sample');
      await tester.pumpAndSettle();
      expect(find.text('sample-entry'), findsOneWidget);
      expect(find.text('other-entry'), findsNothing);
      await tester.enterText(memberSearch, 'no match');
      await tester.pumpAndSettle();
      expect(find.text(strings.emptyManagementSearch), findsOneWidget);
      await tester.enterText(memberSearch, 'sample');
      await tester.pumpAndSettle();
      expect(find.text('Muted'), findsNothing);
      final rowActions = find.byKey(
        const ValueKey('plugin-row-actions-sample-entry'),
      );
      expect(find.byType(Checkbox), findsNothing);
      Future<void> selectMute(String title, bool checked) async {
        await tap(rowActions);
        final item = find.text(title);
        final menu = find.ancestor(
          of: item,
          matching: find.byWidgetPredicate((widget) => widget is PopupMenuItem),
        );
        final leading = find.descendant(
          of: menu,
          matching: find.byIcon(
            checked ? Icons.volume_up_outlined : Icons.volume_off_outlined,
          ),
        );
        final check = find.descendant(
          of: menu,
          matching: find.byIcon(Icons.check_rounded),
        );
        expect(
          tester.getCenter(leading).dx,
          lessThan(tester.getTopLeft(item).dx),
        );
        expect(check, checked ? findsOneWidget : findsNothing);
        if (checked) {
          expect(
            tester.getCenter(check).dx,
            greaterThan(tester.getCenter(item).dx),
          );
        }
        await tap(menu);
      }

      await selectMute('Mute messages', false);
      expect(muteWrites, 1);
      expect(find.widgetWithText(ListTile, 'Muted'), findsOneWidget);
      expect(find.byType(AlertDialog), findsNothing);
      await selectMute('Unmute messages', true);
      expect(muteWrites, 2);
      expect(find.text('Muted'), findsNothing);
      await tap(find.text('Group list'));
      expect(memberSearch, findsNothing);
      final groupSearch = find.byKey(const ValueKey('search-plugin-groups'));
      expect(groupSearch, findsOneWidget);
      await tester.enterText(groupSearch, 'wrong');
      await tap(find.byTooltip('Search group IDs'));
      expect(find.text(strings.managementInvalidKeySearch), findsOneWidget);
      await tester.enterText(groupSearch, 'group:AB');
      await tap(find.byTooltip('Search group IDs'));
      expect(find.text('last-group'), findsOneWidget);
      await tester.enterText(groupSearch, '');
      await tester.pumpAndSettle();
      await tap(find.text(strings.nextManagementPage));
      expect(find.text('last-group'), findsOneWidget);
      await tap(find.byTooltip(strings.pluginActions));
      await tap(find.text('View group'));
      expect(page, ClientPage.serverPluginDetails);
      expect(find.byType(AlertDialog), findsNothing);
      expect(find.text('last-group'), findsOneWidget);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      tester.view.physicalSize = const Size(360, 450);
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(find.text('group-member-1').hitTestable(), findsOneWidget);
      expect(find.text('group-member-16').hitTestable(), findsNothing);
      final scroll = find.descendant(
        of: find.byType(PageBody),
        matching: find.byType(SingleChildScrollView),
      );
      await tester.dragUntilVisible(
        find.text('group-member-16').hitTestable(),
        scroll,
        const Offset(0, -230),
      );
      expect(find.text('group-member-16').hitTestable(), findsOneWidget);
      await goBack(ClientPage.serverPluginSettings);
      expect(find.text('last-group'), findsOneWidget);
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
      await tester.pumpAndSettle();
      await tap(find.text('Members'));
      await tester.enterText(memberSearch, 'sample');
      await tester.pumpAndSettle();
      await tap(find.byTooltip(strings.pluginActions));
      await tap(find.text('Remove entry'));
      await tap(find.text(strings.cancel));
      expect(removals, 0);
      await tap(find.byTooltip(strings.pluginActions));
      await tap(find.text('Remove entry'));
      await tap(find.widgetWithText(FilledButton, 'Remove entry'));
      expect(removals, 1);
      expect(find.text('Updated'), findsNothing);
      await goBack(ClientPage.serverPlugins);
      await goBack(ClientPage.serverManagement);
      await openPage(ClientPage.serverUsers);
      await openPage(ClientPage.serverRegistration);
      expect(registrationListReads, 0);
      expect(find.text('review@example.test'), findsNothing);
      await openPage(ClientPage.registrationApplications);
      expect(registrationListReads, 1);
      expect(find.text('review@example.test'), findsOneWidget);
      expect(find.textContaining('macOS'), findsOneWidget);
      final approve = find.byTooltip(strings.registrationApprove);
      await tester.ensureVisible(approve);
      await tester.tap(approve);
      await tester.pumpAndSettle();
      expect(find.text('review@example.test'), findsNothing);
      expect(find.text(strings.registrationNoRequests), findsOneWidget);
      await goBack(ClientPage.serverRegistration);
      expect(registrationListReads, 1);
      final policy = find.byKey(const ValueKey('registration-approval-switch'));
      expect(tester.widget<Switch>(policy).value, isTrue);
      await tester.ensureVisible(policy);
      await tester.tap(
        find.descendant(
          of: find.ancestor(
            of: policy,
            matching: find.byType(SettingsSwitchRow),
          ),
          matching: find.text(strings.registrationApprovals),
        ),
      );
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(policy).value, isTrue);
      await tester.tap(policy);
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(policy).value, isFalse);

      final domains = find.byKey(const ValueKey('registration-mail-domains'));
      final domainInput = find.byKey(
        const ValueKey('registration-mail-domains-input'),
      );
      await tap(domains);
      expect(tester.widget<TextFormField>(domainInput).initialValue, '');
      await tester.enterText(
        domainInput,
        'QQ.COM\n163.com,${' ' * 2400}yeah.net',
      );
      await tap(find.byKey(const ValueKey('registration-mail-domains-save')));
      expect(mailDomains, ['163.com', 'qq.com', 'yeah.net']);
      await tap(domains);
      expect(
        tester.widget<TextFormField>(domainInput).initialValue,
        '163.com\nqq.com\nyeah.net',
      );
      await tap(find.text(strings.cancel));

      await tap(find.byKey(const ValueKey('registration-mail-sender')));
      final senderEmail = find.widgetWithText(
        TextField,
        strings.registrationMailSenderAddress,
      );
      final senderAuth = find.widgetWithText(
        TextField,
        strings.registrationMailSenderPassword,
      );
      final saveSender = find.widgetWithText(FilledButton, strings.save);
      expect(find.text(strings.registrationMailSenderPending), findsOneWidget);
      expect(find.text(strings.registrationMailSenderHelp), findsNothing);
      expect(
        find.byTooltip(strings.registrationMailSenderHelp),
        findsOneWidget,
      );
      expect(tester.widget<FilledButton>(saveSender).onPressed, isNull);
      expect(tester.widget<TextField>(senderAuth).obscureText, isTrue);
      await tester.enterText(senderEmail, 'new@example.test');
      await tester.enterText(senderAuth, 'x' * 257);
      await tester.pump();
      expect(tester.widget<FilledButton>(saveSender).onPressed, isNull);
      await tester.enterText(senderAuth, 'synthetic-auth');
      await tap(find.byTooltip(strings.showInput));
      expect(tester.widget<TextField>(senderAuth).obscureText, isFalse);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      await tester.pumpAndSettle();
      expect(tester.widget<TextField>(senderAuth).obscureText, isTrue);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pumpAndSettle();
      await tap(saveSender);
      expect(senderMailbox, 'new@example.test');
      expect(senderRevision, 2);
      expect(
        find.text(strings.registrationMailSenderSaveConfirmed),
        findsOneWidget,
      );
      expect(senderAuth, findsNothing);
      await tap(find.byKey(const ValueKey('registration-mail-sender')));
      expect(find.text(strings.registrationMailSenderSaved), findsOneWidget);
      expect(find.text('new@example.test'), findsOneWidget);
      expect(tester.widget<TextField>(senderAuth).controller?.text, isEmpty);
      await tap(find.widgetWithText(TextButton, strings.close));

      await openPage(ClientPage.registrationMailTemplate);
      final subject = find.byKey(const ValueKey('registration-mail-subject'));
      final body = find.byKey(const ValueKey('registration-mail-body'));
      final saveMail = find.widgetWithText(FilledButton, strings.save);
      expect(find.text('Enter 12345678.'), findsOneWidget);
      final oversized = '{{code}}${'x' * maxMailBodyBytes}';
      await tester.enterText(body, oversized);
      await tester.pumpAndSettle();
      expect(tester.widget<TextField>(body).controller!.text, oversized);
      await tap(saveMail);
      expect(find.text(strings.registrationMailBodyInvalid), findsOneWidget);
      await tap(find.widgetWithText(TextButton, strings.close));
      expect(mailRevision, 0);
      await tester.enterText(body, 'Missing code');
      await tester.pumpAndSettle();
      expect(find.text(strings.registrationMailBodyInvalid), findsNothing);
      await tap(saveMail);
      expect(find.text(strings.registrationMailBodyInvalid), findsOneWidget);
      await tap(find.widgetWithText(TextButton, strings.close));
      expect(mailRevision, 0);
      await tester.enterText(subject, 'Welcome aboard');
      await tester.enterText(body, 'Use {{code}} to create your account.');
      await tester.pumpAndSettle();
      expect(find.text('Use 12345678 to create your account.'), findsOneWidget);
      await tap(saveMail);
      expect(mailRevision, 1);
      expect(customMail?['subject'], 'Welcome aboard');
      expect(find.text(strings.registrationMailSaved), findsOneWidget);
      await goBack(ClientPage.serverRegistration);
      expect(tester.widget<Switch>(policy).value, isFalse);
      await openPage(ClientPage.registrationMailTemplate);
      expect(
        tester.widget<TextField>(subject).controller?.text,
        'Welcome aboard',
      );
      mailRevision++;
      await tester.enterText(subject, 'Stale change');
      await tester.pumpAndSettle();
      await tap(saveMail);
      expect(find.text(strings.registrationMailChanged), findsOneWidget);
      await tap(find.widgetWithText(TextButton, strings.close));
      expect(customMail?['subject'], 'Welcome aboard');
      expect(tester.widget<FilledButton>(saveMail).onPressed, isNull);
      await tap(find.text(strings.registrationMailReload));
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(360, 630);
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(tester.getSize(subject).width, lessThan(360));
      await tap(find.text(strings.registrationMailRestore));
      loseMailReceipt = true;
      await tap(saveMail);
      expect(customMail, isNull);
      expect(mailRevision, 3);
      expect(find.text(strings.registrationMailUnknown), findsOneWidget);
      await tap(find.widgetWithText(TextButton, strings.close));
      expect(tester.widget<FilledButton>(saveMail).onPressed, isNull);
      await tap(find.text(strings.registrationMailReload));
      expect(find.text('Enter 12345678.'), findsOneWidget);
      await goBack(ClientPage.serverRegistration);
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
      await tester.pumpAndSettle();
      await goBack(ClientPage.account);
      expect(find.byType(PageHeader), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(PageHeader),
          matching: find.byType(TextButton),
        ),
        findsNothing,
      );
      await tap(find.byKey(const ValueKey('account-server-management')));
      await openPage(ClientPage.serverPlugins);
      bindingOnly = true;
      await tap(find.byTooltip(strings.refreshServerStatus));
      await pluginAction(strings.serverPluginClientBindingChange);
      expect(page, ClientPage.serverPluginInstallation);
      final planInput = find.byKey(const ValueKey('server-plugin-plan'));
      await tester.enterText(planInput, '${publicationDigest}0');
      await tester.pumpAndSettle();
      final publish = find.widgetWithText(
        FilledButton,
        strings.publishServerPlugin,
      );
      expect(tester.widget<FilledButton>(publish).onPressed, isNull);
      await tester.enterText(planInput, publicationDigest);
      await tester.pumpAndSettle();
      await tap(find.widgetWithText(FilledButton, strings.publishServerPlugin));
      expect(
        find.byWidgetPredicate(
          (widget) =>
              widget is AlertDialog &&
              widget.title is Text &&
              (widget.title as Text).data ==
                  strings.serverPluginClientBindingChange,
        ),
        findsOneWidget,
      );
      expect(find.textContaining('cd' * 32), findsWidgets);
      await tap(find.text(strings.cancel));
      expect(published, isFalse);
      bindingOnly = false;
      await goBack(ClientPage.serverPlugins);
      await tap(find.byTooltip(strings.refreshServerStatus));
      await tap(find.byKey(const ValueKey('server-plugin-menu-extension')));
      await tap(find.text(strings.uninstallPlugin));
      expect(page, ClientPage.serverPluginInstallation);
      expect(find.text(strings.serverPluginDataRetained), findsOneWidget);
      expect(find.textContaining(strings.serverPluginUpdate), findsOneWidget);
      expect(find.textContaining('cd' * 32), findsOneWidget);
      final digest = find.byKey(const ValueKey('server-plugin-plan'));
      await tester.enterText(digest, 'a' * 64);
      await tester.pumpAndSettle();
      expect(find.text(strings.serverPluginPlanMismatch), findsNothing);
      await tap(find.widgetWithText(FilledButton, strings.publishServerPlugin));
      expect(find.text(strings.serverPluginPlanMismatch), findsOneWidget);
      await tap(find.widgetWithText(TextButton, strings.close));
      expect(published, isFalse);
      await tester.enterText(digest, publicationDigest);
      await tester.pumpAndSettle();
      await tap(find.widgetWithText(FilledButton, strings.publishServerPlugin));
      final confirmation = find.byType(AlertDialog);
      expect(
        find.descendant(
          of: confirmation,
          matching: find.textContaining('ab' * 32),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: confirmation,
          matching: find.textContaining('cd' * 32),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: confirmation,
          matching: find.text(strings.operationAnnouncement),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: confirmation,
          matching: find.text(strings.serverPluginDataRetained),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: confirmation,
          matching: find.textContaining(strings.serverPluginUpdate),
        ),
        findsOneWidget,
      );
      await tap(find.text(strings.cancel));
      expect(maintenancePlan, isNull);
      expect(published, isFalse);
      await tap(find.widgetWithText(FilledButton, strings.publishServerPlugin));
      await tap(find.text(strings.operationAnnouncement));
      await tester.enterText(
        find.byKey(const ValueKey('announcement-title')),
        'Plugin maintenance',
      );
      await tester.enterText(
        find.byKey(const ValueKey('announcement-content')),
        'Plugin packages will change.',
      );
      FocusManager.instance.primaryFocus?.unfocus();
      await tester.pumpAndSettle();
      final save = find.widgetWithText(FilledButton, strings.save);
      await tester.dragUntilVisible(
        save.hitTestable(),
        find.byType(SingleChildScrollView).first,
        const Offset(0, -180),
      );
      await tap(save);
      await tap(find.widgetWithText(FilledButton, strings.saveOperation));
      expect(maintenancePlan, isNotNull);
      expect(published, isFalse);
      expect(find.text(strings.operationSaved), findsOneWidget);
      await tap(find.text(ClientPage.serverMaintenance.label(strings)));
      expect(page, ClientPage.serverMaintenance);
      expect(find.text('Plugin maintenance'), findsOneWidget);
      await confirm(strings.cancelOperation);
      expect(maintenancePlan, isNull);
      await goBack(ClientPage.serverManagement);
      await openPage(ClientPage.serverPlugins);
      await tap(find.byKey(const ValueKey('server-plugin-menu-extension')));
      await tap(find.text(strings.uninstallPlugin));
      await tester.enterText(digest, publicationDigest);
      await tester.pumpAndSettle();
      await confirm(strings.publishServerPlugin);
      expect(find.text(strings.serverPluginPublished), findsOneWidget);
      await goBack(ClientPage.serverPlugins);
      expect(find.text(plugin), findsOneWidget);
      expect(find.text(extension), findsNothing);
      await goBack(ClientPage.serverManagement);
      await confirm(strings.startApplicationService);
      expect(stopped, isFalse);
      await openPage(ClientPage.serverPlugins);
      await account.signOut();
      await tester.pumpAndSettle();
      expect(find.byType(ServerManagementPanel), findsOneWidget);
      expect(find.text('Sample administration'), findsNothing);
    },
  );

  testWidgets(
    'server announcements use system notifications and retain details',
    (tester) async {
      final runtime = TestServerRuntime()..passwordOnly = true;
      final storage = TestServerPreferences();
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(account.dispose);
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      const channel = MethodChannel('app.ekdys/account');
      Map<String, Object> message(String key, String style, String text) => {
        'id': key * 32,
        'style': style,
        'title': 'Server maintenance',
        'publishedAt': 1795431167000,
        'text': text,
      };
      Map<String, Object>? notice = message('a', 'toast', 'Brief notice');
      final archived = message('e', 'dialog', 'Original content');
      final accepted = <String>[];
      var pollReads = 0;
      bool announcementPending = false;
      var systemAllows = true;
      final notifications = <MethodCall>[];
      const notificationChannel = MethodChannel('app.ekdys/client');
      messenger.setMockMethodCallHandler(notificationChannel, (call) async {
        notifications.add(call);
        if (call.method == 'clearClientNotification') return null;
        if (call.method == 'wasTrayAnnouncementNotified') return false;
        return systemAllows;
      });
      addTearDown(
        () => messenger.setMockMethodCallHandler(notificationChannel, null),
      );
      Object poll(Map request) {
        if (request['history'] case final Map history) {
          return {
            'active': false,
            'notice': null,
            'history': {
              'entries': [
                if (history['rule'] == null)
                  {
                    'id': archived['id'],
                    'title': archived['title'],
                    'publishedAt': archived['publishedAt'],
                  },
              ],
              'notice': history['rule'] == archived['id'] ? archived : null,
            },
          };
        }
        pollReads++;
        if (request['ack'] case final String id) {
          expect(id, notice?['id']);
          accepted.add(id);
        }
        final active = notice != null && request['showing'] == notice['id'];
        return {
          'active': active,
          'notice': active || accepted.contains(notice?['id']) ? null : notice,
        };
      }

      messenger.setMockMethodCallHandler(
        channel,
        (call) async => switch (call.method) {
          'signIn' => {
            'id': 'user:${'b' * 32}',
            'traffic': {'uploaded': 1, 'downloaded': 1, 'elapsedMicros': 1},
          },
          'announcement' => poll(call.arguments as Map),
          'cancel' => null,
          _ => throw StateError(call.method),
        },
      );
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await account.saveServer(runtime.origin, Uint8List.fromList([123, 125]));
      await account.signIn({});
      final navigator = GlobalKey<NavigatorState>();
      final strings = ClientStrings.resolve(const Locale('en'));
      await tester.pumpWidget(
        MaterialApp(
          navigatorKey: navigator,
          builder: (_, child) => ServerAnnouncements(
            connection: account,
            navigator: navigator,
            strings: strings,
            notifications: SystemNotifications(),
            onPendingChanged: (pending) => announcementPending = pending,
            child: child!,
          ),
          home: const Scaffold(body: Center(child: Text('Workspace'))),
        ),
      );
      await tester.pumpAndSettle();
      final posted = notifications.where(
        (call) => call.method == 'showClientNotification',
      );
      final prompt = [
        'announcement',
        strings.serverAnnouncement,
        strings.announcementNotificationPrompt,
      ];
      expect(posted.single.arguments, prompt);
      final beforeFocusChanges = pollReads;
      for (var i = 0; i < 4; i++) {
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.inactive,
        );
        await tester.pump(const Duration(seconds: 1));
        tester.binding.handleAppLifecycleStateChanged(
          AppLifecycleState.resumed,
        );
        await tester.pumpAndSettle();
      }
      expect(pollReads, beforeFocusChanges);
      final toast = find.text('Brief notice');
      expect(toast, findsOneWidget);
      expect(announcementPending, isTrue);
      expect(tester.getTopLeft(toast).dy, lessThan(80));
      expect(find.byType(Dialog), findsNothing);
      expect(
        tester
            .getSize(find.byKey(const ValueKey('server-announcement-toast')))
            .width,
        tester.view.physicalSize.width / tester.view.devicePixelRatio,
      );
      expect(accepted, ['a' * 32]);
      await tester.pump(const Duration(seconds: 8));
      expect(toast, findsNothing);
      expect(announcementPending, isFalse);
      notice = message('c', 'dialog', 'Maintenance notice');
      await tester.pump(const Duration(seconds: 30));
      await tester.pumpAndSettle();
      expect(find.byType(Dialog), findsOneWidget);
      expect(find.text('Server maintenance'), findsOneWidget);
      expect(find.text('Maintenance notice'), findsOneWidget);
      expect(announcementPending, isTrue);
      expect(accepted, ['a' * 32, 'c' * 32]);
      expect(posted, hasLength(2));
      expect(find.text(strings.close), findsNothing);
      await tester.tapAt(const Offset(8, 8));
      await tester.pumpAndSettle();
      await tester.pump(const Duration(seconds: 30));
      expect(find.byType(Dialog), findsNothing);
      expect(announcementPending, isFalse);
      systemAllows = false;
      notice = message('d', 'dialog', 'Current notice');
      await tester.pump(const Duration(seconds: 30));
      await tester.pumpAndSettle();
      expect(find.text('Current notice'), findsOneWidget);
      expect(posted, hasLength(2));
      notice = null;
      await tester.pump(const Duration(seconds: 30));
      await tester.pumpAndSettle();
      expect(find.byType(Dialog), findsNothing);
      final beforeDeniedBackground = pollReads;
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      await tester.pump(const Duration(minutes: 2));
      expect(pollReads, beforeDeniedBackground);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pumpAndSettle();
      systemAllows = true;
      notice = message('f', 'dialog', 'Private announcement');
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      await tester.pump(const Duration(minutes: 1));
      expect(posted, hasLength(3));
      expect(posted.last.arguments, prompt);
      expect(accepted, isNot(contains('f' * 32)));
      final beforeIdle = pollReads;
      await tester.pump(const Duration(minutes: 2));
      expect(pollReads, beforeIdle);
      expect(posted, hasLength(3));
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pumpAndSettle();
      expect(notifications.last.method, 'clearClientNotification');
      expect(notifications.last.arguments, 'announcement');
      expect(posted, hasLength(3));
      expect(find.text('Private announcement'), findsOneWidget);
      expect(accepted, contains('f' * 32));
      expect(
        notifications.where(
          (call) =>
              call.method == 'notificationPermission' && call.arguments == true,
        ),
        hasLength(1),
      );
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: AccountAnnouncementsPanel(
              connection: account,
              strings: strings,
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Server maintenance'));
      await tester.pumpAndSettle();
      expect(find.text('Original content'), findsOneWidget);
      expect(find.byType(AnnouncementSurface), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
      await account.close();
    },
  );

  test('tray localizes once and waits for cleanup before quit', () async {
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    const channel = MethodChannel('app.ekdys/desktop');
    const codec = StandardMethodCodec();
    final calls = <MethodCall>[];
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call);
      return call.method == 'configure' ? true : null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final quitting = Completer<void>();
    var quits = 0;
    final pages = <String>[];
    final tray = DesktopTray(
      beforeQuit: () async {
        quits++;
        await quitting.future;
      },
      onOpen: pages.add,
    );
    tray.update(
      ClientStrings.resolve(const Locale('en')),
      keyboardPresent: true,
    );
    tray.update(
      ClientStrings.resolve(const Locale('en')),
      keyboardPresent: true,
    );
    await Future<void>.delayed(Duration.zero);
    expect(calls.length, 1);
    expect((calls.single.arguments as Map)['quit'], 'Quit');
    final apple = {
      TargetPlatform.macOS,
      TargetPlatform.iOS,
    }.contains(defaultTargetPlatform);
    final primary = apple ? 'Cmd' : 'Ctrl';
    final primaryMask = apple ? 8 : 1;
    Map getMenu() => calls.last.arguments as Map;
    Map getHints() => getMenu()['shortcuts'] as Map;
    expect(getMenu()['plugins'], 'Plugins');
    expect(getMenu()['settings'], 'Settings');
    expect(getMenu()['account'], 'User');
    expect(getMenu()['accountAction'], 'Sign in');
    expect(getMenu().containsKey('show'), isFalse);
    expect(getHints(), {
      'plugins': ['1', primaryMask, '$primary+1'],
      'settings': [',', primaryMask, '$primary+,'],
      'accountAction': ['A', primaryMask | 4, '$primary+Shift+A'],
    });
    final signIn = getMenu()['accountActionId'] as String;
    expect(signIn, startsWith('signIn:'));
    expect(getMenu()['switchAccountId'], isEmpty);

    Future<void> action(String value) async {
      final completed = Completer<void>();
      await messenger.handlePlatformMessage(
        'app.ekdys/desktop',
        codec.encodeMethodCall(MethodCall('action', value)),
        (_) => completed.complete(),
      );
      await completed.future;
    }

    await action('show');
    expect(calls.last.method, 'show');
    expect(pages, isEmpty);
    for (final page in ['plugins', 'settings']) {
      await action(page);
      expect(calls.last.method, 'show');
      expect(pages.last, page);
    }
    await action('switchAccount');
    expect(pages.last, 'settings');
    await action(signIn);
    expect(pages.last, 'account');
    tray.update(
      ClientStrings.resolve(const Locale('en')),
      keyboardPresent: true,
      accountAction: AccountAction.signOut,
    );
    await Future<void>.delayed(Duration.zero);
    expect(getMenu()['accountAction'], 'Sign out');
    expect(getHints()['accountAction'], [
      'A',
      primaryMask | 4,
      '$primary+Shift+A',
    ]);
    final signOut = getMenu()['accountActionId'] as String;
    final switchAccount = getMenu()['switchAccountId'] as String;
    expect(signOut, startsWith('signOut:'));
    expect(switchAccount, startsWith('switchAccount:'));
    final beforeStaleAccount = pages.length;
    await action(signIn);
    expect(pages.length, beforeStaleAccount);
    expect(getMenu()['switchAccount'], 'Switch account');
    await action(switchAccount);
    expect(pages.last, 'switchAccount');
    await action(signOut);
    expect(pages.last, 'account');
    tray.update(
      ClientStrings.resolve(const Locale('en')),
      keyboardPresent: true,
      entry: (owner: tray, generation: 1, label: 'Counter'),
    );
    await Future<void>.delayed(Duration.zero);
    final entry =
        ((calls.last.arguments as Map)['entries'] as List).single as Map;
    final token = entry['id'] as String;
    expect(entry['label'], 'Counter');
    expect(getHints()['workspace'], ['2', primaryMask, '$primary+2']);
    final configured = calls.length;
    tray.update(
      ClientStrings.resolve(const Locale('en')),
      keyboardPresent: true,
      entry: (owner: tray, generation: 1, label: 'Counter'),
    );
    await Future<void>.delayed(Duration.zero);
    expect(calls, hasLength(configured));
    await action(token);
    expect(pages.last, 'plugin');
    final opened = pages.length;
    tray.update(
      ClientStrings.resolve(const Locale('en')),
      keyboardPresent: true,
      entry: (owner: tray, generation: 2, label: 'Counter'),
    );
    await Future<void>.delayed(Duration.zero);
    final replacement =
        (((calls.last.arguments as Map)['entries'] as List).single as Map)['id']
            as String;
    expect(replacement, isNot(token));
    await action(token);
    expect(pages.length, opened);
    tray.update(
      ClientStrings.resolve(const Locale('en')),
      keyboardPresent: true,
    );
    await Future<void>.delayed(Duration.zero);
    expect((calls.last.arguments as Map)['entries'], isEmpty);
    expect(getHints().containsKey('workspace'), isFalse);
    await action(replacement);
    expect(pages.length, opened);
    tray.update(
      ClientStrings.resolve(const Locale('zh')),
      keyboardPresent: true,
    );
    await Future<void>.delayed(Duration.zero);
    expect(getMenu()['settings'], '设置');
    expect(getHints()['settings'], [',', primaryMask, '$primary+,']);
    final strings = ClientStrings.resolve(const Locale('zh'));
    final custom = ClientKeymap.read({
      'settings': 'Primary+K',
      'plugins': '',
      'account': null,
    });
    tray.update(strings, keyboardPresent: true, keymap: custom);
    await Future<void>.delayed(Duration.zero);
    expect((calls.last.arguments as Map)['plugins'], '插件');
    expect(getMenu()['settings'], '设置');
    expect(getHints(), {
      'settings': ['K', primaryMask, '$primary+K'],
    });
    expect((calls.last.arguments as Map)['accountAction'], '登录');
    final afterChange = calls.length;
    tray.update(
      strings,
      keyboardPresent: true,
      keymap: ClientKeymap.read(custom.toJson()),
    );
    await Future<void>.delayed(Duration.zero);
    expect(calls.length, afterChange);
    tray.update(strings, keymap: custom, keyboardPresent: false);
    await Future<void>.delayed(Duration.zero);
    expect(getMenu()['settings'], '设置');
    expect(getHints(), isEmpty);
    expect((calls.last.arguments as Map).containsKey('hide'), isFalse);
    final quit = action('quit');
    await Future<void>.delayed(Duration.zero);
    expect(calls.where((call) => call.method == 'quit'), isEmpty);
    quitting.complete();
    await quit;
    expect(quits, 1);
    expect(calls.last.method, 'quit');
    await tray.close();
    await tray.close();
    expect(calls.where((call) => call.method == 'dispose').length, 1);
  });
}

class _ServerUpdateRuntime extends TestServerRuntime {
  static const repository =
      'https://github.com/ekdys-fixture/plugins#release=chat';
  int updateChecks = 0;

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    if (operation != 'server_plugin_check_update') {
      return super.request(
        operation,
        fields,
        body: body,
        beforeSend: beforeSend,
        onProgress: onProgress,
      );
    }
    expect(fields, {
      'name': 'dev.test.application',
      'sha256': '01' * 32,
      'version': '0.1.1',
      'repository': repository,
    });
    updateChecks++;
    return {
      'sequence': 1,
      'status': 'plugin_update_available',
      'version': '0.1.2',
      'tag': 'plugin-chat-v0.1.2',
      'sha256': '04' * 32,
      'repository': repository,
    };
  }
}
