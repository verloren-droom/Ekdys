import 'package:ekdys_client/widgets/brand_logo.dart';

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/platform/bundled_cli_command.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/plugin_inspection.dart';
import 'package:ekdys_client/bridge/plugin_metadata.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:ekdys_client/bridge/plugin_view.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/file_drop_target.dart';
import 'package:ekdys_client/widgets/client_notice.dart';
import 'package:ekdys_client/widgets/navigation/navigation_entry.dart';
import 'package:ekdys_client/widgets/plugins/plugin_consent_dialog.dart';
import 'package:ekdys_client/widgets/server/server_settings_row.dart';
import 'package:ekdys_client/widgets/server/server_setup_dialog.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/keyboard.dart';
import 'support/server_connection.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final serverEntry = find.byKey(const ValueKey('server-settings'));

  test('all supported permissions have localized names and scope details', () {
    final fixtures = jsonDecode(
      File('../../tests/fixtures/plugin-manifests.json').readAsStringSync(),
    ) as List;
    final names = <String>{
      for (final example in fixtures)
        if (example['valid'] == true)
          for (final permission in example['manifest']['permissions'])
            permission['capability'] as String,
    };
    for (final language in clientLanguages) {
      final strings = ClientStrings(language);
      final translations = jsonDecode(
        File('i18n/${language.tag}/permissions.json').readAsStringSync(),
      ) as Map;
      final unknown = strings.permissionText('client.unknown');
      for (final capability in names) {
        final text = strings.permissionText(capability);
        expect(
          text.description,
          isNot(unknown.description),
          reason: capability,
        );
        expect(translations.values, containsAll([text.name, text.description]));
      }
      expect(
        strings.permissionText('client.cameraCapture').description,
        unknown.description,
      );
      final provider = 'a.${'b' * 94}';
      final api = 'a' * 32;
      final op = 'b' * 32;
      final scope = 'api:$provider/$api/1/$op';
      final raw = {
        'capability': 'host.app.invoke',
        'required': true,
        'scope': scope,
        'purpose': '字' * 85,
      };
      final permission = parsePluginPermissions([raw]).single;
      final description = strings.permissionScope(permission.scope);
      expect(description, contains(provider));
      expect(description, contains(api));
      expect(description, contains(op));
      expect(description, isNot(contains('api:')));
      expect(
        () => parsePluginPermissions([
          {...raw, 'scope': '${scope}a'},
        ]),
        throwsFormatException,
      );
      expect(
        () => parsePluginPermissions([
          {...raw, 'purpose': '字' * 86},
        ]),
        throwsFormatException,
      );
    }
  });

  test(
    'native server profiles cancel, drain and recover without a CLI',
    () async {
      const channel = MethodChannel('app.ekdys/server-profile');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final runtime = CliConnection(nativeServerProfiles: true);
      addTearDown(runtime.dispose);
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final reply = Completer<String>();
      final cancellation = Completer<void>();
      const origin = 'https://fixture.example.test';
      const receipt = '{"status":"server_profile"}';
      final profile = utf8.encode('{}');
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'cancel') {
          cancellation.complete();
          return null;
        }
        expect(call.method, 'inspect');
        expect(call.arguments['profile'], profile);
        if (call.arguments['expectedOrigin'] != null) {
          expect(call.arguments['expectedOrigin'], origin);
          expect(call.arguments['discoverServices'], isTrue);
          return reply.future;
        }
        expect(call.arguments['discoverServices'], isFalse);
        return receipt;
      });
      expect(runtime.serverProfileAvailable, isTrue);
      final pending = runtime.requestServerProfile(
        profile,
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
        runtime.requestServerProfile(profile, discoverServices: false),
        throwsA(isA<CliOperationError>()),
      );
      reply.complete(receipt);
      await cancelled;
      await closing;
      expect(
        await runtime.requestServerProfile(profile, discoverServices: false),
        jsonDecode(receipt),
      );
    },
  );

  if (Platform.environment['EKDYS_TEST_INSTALLED_CLI'] case final String path) {
    test(
      'public CLI remains available after a library startup failure',
      () async {
        final directory = await Directory.systemTemp.createTemp('Ekdys 安装 ');
        addTearDown(() => directory.delete(recursive: true));
        final blocked = File(
          '${directory.path}${Platform.pathSeparator}library',
        );
        await blocked.writeAsString('a file cannot be a plugin library');
        final runtime = CliConnection(
          executable: path,
          pluginDirectory: blocked.path,
          verifyInstalledExecutable: true,
        );
        addTearDown(runtime.dispose);
        await runtime.connect(path);
        addTearDown(runtime.close);
        expect(runtime.capabilities, isEmpty);
        expect(runtime.serverProfileAvailable, isTrue);
        await expectLater(
          runtime.requestServerProfile(
            utf8.encode('{}'),
            discoverServices: false,
          ),
          throwsA(
            isA<CliOperationError>().having(
              (error) => error.code,
              'code',
              'server_request_invalid',
            ),
          ),
        );
      },
    );
    test(
      'public CLI sends profile bytes through the installed executable',
      () async {
        final cli = await BundledCliCommand.locate(path);
        expect(cli, isNotNull);
        final (exit, output, error) = await cli!.run(
          ['server', 'public-profile', 'inspect'],
          input: utf8.encode('{}'),
          timeout: const Duration(seconds: 5),
          maxOutputBytes: 4096,
          unavailable: 'server_runtime_unavailable',
          failed: 'server_profile_response_invalid',
        );
        expect(exit, isNot(0));
        expect(output, isEmpty);
        expect(utf8.decode(error).trim(), 'server_request_invalid');
      },
    );
    test(
      'public CLI releases a command after output overflow or cancellation',
      () async {
        final cli = (await BundledCliCommand.locate(path))!;
        Future<CliCommandResult> buildInfo(
          int limit, [
          CliCommandCancellation? cancellation,
        ]) => cli.run(
          ['update', 'build-info'],
          maxOutputBytes: limit,
          timeout: const Duration(seconds: 5),
          cancellation: cancellation,
          unavailable: 'unavailable',
          failed: 'command_failed',
        );
        final failed = throwsA(
          isA<FormatException>().having(
            (e) => e.message,
            'message',
            'command_failed',
          ),
        );
        await expectLater(buildInfo(1), failed);
        await expectLater(
          buildInfo(8192, CliCommandCancellation()..cancel()),
          failed,
        );
        final (exit, output, diagnostic) = await buildInfo(8192);
        expect(exit, 0);
        expect(output, isNotEmpty);
        expect(diagnostic, isEmpty);
      },
    );
    test('public CLI checks updates for the exact inspected folder', () async {
      final cli = (await BundledCliCommand.locate(path))!;
      final directory = await Directory.systemTemp.createTemp('Ekdys 插件 ');
      addTearDown(() => directory.delete(recursive: true));
      final manifest = File(
        '../../tests/fixtures/plugins/probe-js/plugin.json',
      );
      final script = File('../../tests/fixtures/plugins/probe-js/plugin.js');
      final record =
          jsonDecode(await manifest.readAsString()) as Map<String, dynamic>;
      record.remove('repository');
      final separator = Platform.pathSeparator;
      await File('${directory.path}${separator}plugin.json')
          .writeAsString(jsonEncode(record));
      final entry = await script.copy('${directory.path}${separator}plugin.js');
      final inspection = await inspectBundledPlugin(
        cli,
        directory.path,
        archive: false,
      );
      Future<PluginUpdateCheck> check() => checkBundledPluginUpdate(
        cli,
        directory.path,
        inspection.sha256,
        CliCommandCancellation(),
      );
      expect((await check()).status, PluginUpdateStatus.unavailable);
      final original = await entry.readAsBytes();
      await entry.writeAsBytes([...original, 0x0a]);
      await expectLater(
        check(),
        throwsA(
          isA<FormatException>().having(
            (error) => error.message,
            'message',
            'package_reference_mismatch',
          ),
        ),
      );
      await entry.writeAsBytes(original);
      expect((await check()).status, PluginUpdateStatus.unavailable);
    });
  }

  testWidgets(
    'public CLI capability opens the same server settings',
    (tester) async {
      final runtime = _PublicProfileRuntime();
      final storage = TestServerPreferences();
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(runtime.dispose);
      addTearDown(account.dispose);
      final profile = utf8.encode(jsonEncode({'origin': runtime.origin}));
      expect(await account.saveServer(null, profile), isTrue);
      expect(storage.profile, utf8.decode(profile));
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: ServerSettingsRow(
              account: account,
              strings: ClientStrings.resolve(const Locale('en')),
            ),
          ),
        ),
      );
      await tester.tap(serverEntry);
      await tester.pumpAndSettle();
      expect(find.text(runtime.origin), findsWidgets);
      await tester.tap(find.byKey(const ValueKey('server-check')));
      await tester.pumpAndSettle();
      expect(account.profileStatus, ServerStatus.checked);
      expect(runtime.checks, [null, runtime.origin]);
      expect(account.canSignIn, isFalse);
      expect(storage.profile, utf8.decode(profile));
    },
    variant: const TargetPlatformVariant({
      TargetPlatform.macOS,
      TargetPlatform.windows,
      TargetPlatform.linux,
      TargetPlatform.android,
      TargetPlatform.iOS,
    }),
  );

  testWidgets('settings groups controls and adapts to width and text size', (
    tester,
  ) async {
    mockKeyboardPresence(true);
    tester.view.physicalSize = const Size(1280, 1000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await tester.pumpWidget(
      EkdysClient(
        bridge: ClientBridge(connection: _PublicProfileRuntime()),
        accountCapabilities: testAccountCapabilities,
      ),
    );
    await tester.tap(find.byKey(const ValueKey('navigation-settings')));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('runtime-connection')), findsNothing);
    expect(find.text('CLI connected'), findsNothing);
    final update = find.byKey(const ValueKey('check-updates'));
    final repository = find.byKey(const ValueKey('open-source-repository'));
    for (final action in [update, repository]) {
      expect(
        find.descendant(of: action, matching: find.byType(OutlinedButton)),
        findsOneWidget,
      );
    }
    final shortcuts = find.byKey(const ValueKey('keyboard-shortcuts'));
    final language = find.byKey(const ValueKey('language-select'));
    final themeSelect = find.byKey(const ValueKey('theme-select'));
    final themeImport = find.byKey(const ValueKey('theme-import'));
    final settings = find.byKey(const ValueKey('settings-scroll'));
    expect(
      find.descendant(of: settings, matching: find.byType(Card)),
      findsNWidgets(5),
    );
    for (final control in [shortcuts, language, serverEntry, themeSelect]) {
      expect(tester.getRect(control).right, tester.getRect(update).right);
    }
    expect(
      tester.getRect(themeImport).right,
      lessThan(tester.getRect(themeSelect).left),
    );
    final referenceIcon = find.image(const AssetImage(BrandLogo.client));
    final referenceTitle = find.byKey(const ValueKey('client-version'));
    for (final (graphic, title) in [
      (find.byIcon(Icons.brightness_6_outlined), 'Theme mode'),
      (find.byIcon(Icons.palette_outlined), 'Custom themes'),
      (find.byIcon(Icons.language_rounded), 'Language'),
      (find.byIcon(Icons.keyboard_outlined), 'Keyboard shortcuts'),
      (find.image(const AssetImage(BrandLogo.server)), 'Server'),
    ]) {
      final itemIcon = find.descendant(of: settings, matching: graphic);
      final itemTitle = find.descendant(
        of: settings,
        matching: find.text(title),
      );
      expect(
        tester.getRect(itemIcon).left,
        tester.getRect(referenceIcon).left,
        reason: title,
      );
      expect(
        tester.getRect(itemTitle).left,
        tester.getRect(referenceTitle).left,
        reason: title,
      );
    }
    expect(
      find.descendant(of: language, matching: find.byType(OutlinedButton)),
      findsOneWidget,
    );
    expect(tester.getSize(language).width, lessThan(176));
    final option = find.byKey(const ValueKey('language-system'));
    final selected = find.descendant(
      of: option,
      matching: find.byIcon(Icons.check_rounded),
    );
    await tester.tap(language);
    await tester.pumpAndSettle();
    expect(selected, findsOneWidget);
    final menu = tester.getRect(option);
    expect(menu.top, greaterThan(tester.getRect(language).bottom));
    expect(menu.right, closeTo(tester.getRect(language).right, 10));
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    expect(option, findsNothing);
    expect(
      tester.getCenter(update).dy,
      tester.getCenter(find.byKey(const ValueKey('client-version'))).dy,
    );
    expect(find.text('Server'), findsOneWidget);
    expect(
      find.descendant(of: settings, matching: find.byIcon(Icons.info_outline)),
      findsNothing,
    );
    await tester.ensureVisible(serverEntry);
    await tester.tap(serverEntry);
    await tester.pumpAndSettle();
    expect(find.text('Server configuration'), findsOneWidget);
    final dialog = find.byType(ServerSetupDialog);
    final importButton = find.byKey(const ValueKey('server-import'));
    final serverTitle = find.text('Server');
    expect(
      find.descendant(of: importButton, matching: find.text('Import')),
      findsOneWidget,
    );
    final close = find.byKey(const ValueKey('server-close'));
    expect(find.byKey(const ValueKey('server-origin-input')), findsOneWidget);
    expect(find.byKey(const ValueKey('server-save')), findsOneWidget);
    expect(find.descendant(of: dialog, matching: importButton), findsNothing);
    expect(
      tester.getRect(importButton).right,
      lessThan(tester.getRect(serverEntry).left),
    );
    expect(find.text('Sign in'), findsNothing);
    await tester.tap(find.text('Close'));
    await tester.pumpAndSettle();
    final appearance = find.text('Appearance');
    final general = find.text('General');
    final privacy = find.text('Privacy');
    final connection = find.text('Connection');
    final about = find.text('About');
    tester.view.physicalSize = const Size(1560, 1000);
    await tester.pumpAndSettle();
    expect(tester.getTopLeft(appearance).dy, tester.getTopLeft(privacy).dy);
    expect(tester.getTopLeft(appearance).dx, tester.getTopLeft(general).dx);
    expect(
      tester.getTopLeft(general).dx,
      lessThan(tester.getTopLeft(connection).dx),
    );
    expect(tester.getTopLeft(connection).dx, tester.getTopLeft(about).dx);
    final privacyCard = find.ancestor(of: privacy, matching: find.byType(Card));
    expect(
      find.descendant(of: privacyCard, matching: find.text('Hide this device')),
      findsOneWidget,
    );
    expect(find.byKey(const ValueKey('settings-screen-privacy')), findsNothing);

    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await tester.pumpAndSettle();
    expect(tester.getTopLeft(appearance).dx, tester.getTopLeft(connection).dx);
    tester.platformDispatcher.clearTextScaleFactorTestValue();
    tester.view.physicalSize = const Size(320, 640);
    await tester.pumpAndSettle();
    expect(tester.getTopLeft(appearance).dx, tester.getTopLeft(connection).dx);
    expect(
      tester.getTopLeft(general).dy,
      lessThan(tester.getTopLeft(privacy).dy),
    );
    expect(tester.getRect(themeSelect).right, tester.getRect(language).right);
    await tester.ensureVisible(serverEntry);
    await tester.pumpAndSettle();
    final serverIcon = find.descendant(
      of: importButton,
      matching: find.byIcon(Icons.file_open_outlined),
    );
    final themeIcon = find.descendant(
      of: themeImport,
      matching: find.byIcon(Icons.file_open_outlined),
    );
    expect(
      find.descendant(of: importButton, matching: find.text('Import')),
      findsNothing,
    );
    expect(
      find.descendant(of: importButton, matching: find.byTooltip('Import')),
      findsOneWidget,
    );
    expect(
      tester.widget<Icon>(serverIcon).size,
      tester.widget<Icon>(themeIcon).size,
    );
    expect(
      tester.getCenter(importButton).dy,
      closeTo(tester.getCenter(serverEntry).dy, 1),
    );
    expect(
      tester
          .getRect(find.byKey(const ValueKey('server-origin')))
          .contains(
            Offset(
              tester.getCenter(serverTitle).dx,
              tester.getCenter(importButton).dy,
            ),
          ),
      isTrue,
    );
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    await tester.pumpAndSettle();
    for (final control in [
      language,
      shortcuts,
      serverEntry,
      update,
      repository,
    ]) {
      await tester.ensureVisible(control);
      await tester.pumpAndSettle();
      final bounds = tester.getRect(control);
      expect(bounds.left, greaterThanOrEqualTo(0));
      expect(bounds.right, lessThanOrEqualTo(320));
      expect(control.hitTestable(), findsOneWidget);
    }
    expect(
      find.descendant(
        of: repository,
        matching: find.byTooltip('Source repository · GitHub'),
      ),
      findsOneWidget,
    );
    await tester.ensureVisible(serverEntry);
    await tester.tap(serverEntry);
    await tester.pumpAndSettle();
    expect(find.byType(ServerSetupDialog), findsOneWidget);
    expect(tester.getRect(importButton).right, lessThanOrEqualTo(320));
    expect(tester.getRect(close).right, lessThanOrEqualTo(320));
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox.shrink());
  });
  testWidgets(
    'import confirms offline and the manual form verifies or clears saved configuration',
    (tester) async {
      final runtime = TestServerRuntime();
      final storage = TestServerPreferences();
      const accountChannel = MethodChannel('app.ekdys/account');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(accountChannel, (call) async {
        if (call.method != 'forgetLogin') throw MissingPluginException();
        return null;
      });
      addTearDown(
        () => messenger.setMockMethodCallHandler(accountChannel, null),
      );
      final account = AccountConnection(
        capabilities: testAccountCapabilities,
        runtime: runtime,
        storage: storage,
      );
      addTearDown(account.dispose);
      final original = {
        'id': 'sandbox',
        'origin': runtime.origin,
        'address': '127.0.0.1',
        'certificate': '1' * 64,
        'roots': 'synthetic root PEM\n',
        'crl_sha256': '2' * 64,
        'crls': 'synthetic CRL PEM\n',
      };
      final configuration = jsonEncode(original);
      var file = configuration;
      late Uint8List selection;
      var requireAccount = false;
      tester.view.physicalSize = const Size(480, 740);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      Future<void> render() => tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Builder(
              builder: (context) => Column(
                children: [
                  ServerProfileImportButton(
                    key: const ValueKey('test-import'),
                    connection: account,
                    strings: ClientStrings.resolve(const Locale('en')),
                    selectProfile: (_) async => selection = utf8.encode(file),
                    requireAccount: requireAccount,
                  ),
                  TextButton(
                    onPressed: () => showServerSetup(
                      context,
                      account,
                      ClientStrings.resolve(const Locale('en')),
                    ),
                    child: const Text('Open server setup'),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      await render();
      final importer = find.byKey(const ValueKey('test-import'));
      final confirmation = find.byKey(const ValueKey('server-confirm-import'));
      final saved = find.widgetWithText(SnackBar, 'Server configuration saved');
      Future<void> tap(Finder target) async {
        await tester.tap(target);
        await tester.pumpAndSettle();
      }

      await tap(importer);
      expect(find.text(runtime.origin), findsOneWidget);
      expect(storage.profile, isNull);
      await tap(find.text('Cancel'));
      expect(selection, everyElement(0));
      expect(storage.profile, isNull);
      expect(saved, findsNothing);
      await tap(importer);
      await tap(confirmation);
      expect(selection, everyElement(0));
      expect(storage.profile, configuration);
      expect(runtime.checks, [null, null]);
      expect(saved, findsOneWidget);
      await tester.pumpAndSettle(const Duration(seconds: 4));

      file = '{}';
      runtime.errorCode = 'server_request_invalid';
      await tap(importer);
      expect(
        find.textContaining('The server configuration is invalid'),
        findsOneWidget,
      );
      expect(confirmation, findsNothing);
      expect(storage.profile, configuration);
      await tap(find.text('Close'));
      expect(selection, everyElement(0));
      runtime.errorCode = null;

      requireAccount = true;
      await render();
      await tap(importer);
      expect(
        find.text(
          'Import the server configuration provided by your administrator.',
        ),
        findsOneWidget,
      );
      expect(confirmation, findsNothing);
      await tap(find.text('Close'));
      final passwordProfile = jsonEncode({
        ...original,
        'account_authority': '3' * 64,
        'account_deployment': '4' * 64,
      });
      runtime.passwordOnly = true;
      runtime.digest = 'b' * 64;
      final drop = find.descendant(
        of: importer,
        matching: find.byType(FileDropTarget),
      );
      final upload = tester.widget<FileDropTarget>(drop).onDropped({
        'file': Uint8List.fromList(utf8.encode(passwordProfile)),
      }, 'account.json');
      await tester.pump();
      await tester.pumpAndSettle();
      expect(storage.profile, configuration);
      expect(
        confirmation,
        findsOneWidget,
        reason: tester
            .widgetList<Text>(find.byType(Text))
            .map((label) => label.data)
            .join(' | '),
      );
      await tap(confirmation);
      await upload;
      expect(account.hasAccountProfile, isTrue);
      expect(storage.profile, passwordProfile);
      expect(saved, findsOneWidget);
      await tester.pumpAndSettle(const Duration(seconds: 4));

      await tap(find.text('Open server setup'));
      Finder field(String name) => find.byKey(ValueKey('server-$name-input'));
      expect(field('certificate'), findsNothing);
      final details = find.byKey(const ValueKey('server-connection-details'));
      await tap(details);
      expect(find.text(runtime.origin), findsOneWidget);
      expect(field('origin'), findsNothing);
      expect(
        tester.widget<TextFormField>(field('certificate')).controller!.text,
        original['certificate'],
      );
      await tap(details);
      await tap(find.byKey(const ValueKey('server-check')));
      final status = find.byKey(const ValueKey('server-connection-status'));
      expect(
        find.descendant(
          of: status,
          matching: find.text('Last connection check passed'),
        ),
        findsOneWidget,
      );
      expect(runtime.checks.last, runtime.origin);
      final clear = find.byKey(const ValueKey('server-clear'));
      final close = find.byKey(const ValueKey('server-close'));
      expect(tester.getRect(clear).right, lessThan(tester.getRect(close).left));
      await tap(clear);
      expect(clear, findsNothing);
      expect(storage.profile, isNull);
      expect(find.text('Server configuration cleared'), findsOneWidget);
      expect(
        tester.widget<TextFormField>(field('origin')).controller!.text,
        isEmpty,
      );

      await tester.enterText(field('origin'), 'https://accounts.example:59720');
      await tester.pumpAndSettle();
      expect(field('address'), findsOneWidget);
      await tester.enterText(field('origin'), runtime.origin);
      await tester.pumpAndSettle();
      expect(field('address'), findsNothing);
      final save = find.byKey(const ValueKey('server-save'));
      await tap(save);
      expect(find.textContaining('This field is required'), findsOneWidget);
      expect(find.byType(SnackBar), findsNothing);
      await tap(
        find.descendant(
          of: find.byType(AlertDialog).last,
          matching: find.widgetWithText(TextButton, 'Close'),
        ),
      );
      for (final key in ['certificate', 'roots', 'crls', 'crl_sha256']) {
        await tester.ensureVisible(field(key));
        await tester.enterText(field(key), original[key]!);
      }
      runtime.passwordOnly = false;
      runtime.digest = 'c' * 64;
      await tap(save);
      expect(find.byType(ServerSetupDialog), findsNothing);
      expect(account.origin, runtime.origin);
      expect(account.hasAccountProfile, isFalse);
      expect(saved, findsOneWidget);
    },
  );

  testWidgets('account workspace uses the shared server settings', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.physicalSize = const Size(1024, 768);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final bridge =
        ClientBridge(
            connection: _PublicProfileRuntime()
              ..status = RuntimeStatus.disconnected,
          )
          ..status = BridgeStatus.active
          ..plugin = 'dev.test.account-workspace'
          ..view = const PluginView(1, 'Chat', []);
    bridge.library.items = [
      InstalledPlugin(
        'dev.test.account-workspace',
        '0.1.1',
        'a' * 64,
        true,
        serverConnection: true,
      ),
    ];
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final cloud = find.byIcon(Icons.cloud_off_outlined);
    expect(cloud, findsOneWidget);
    final strings = ClientStrings.resolve(const Locale('en'));
    expect(find.byTooltip(strings.pluginConnectionSettings), findsOneWidget);
    expect(find.text('↑ —'), findsOneWidget);
    expect(find.text('↓ —'), findsOneWidget);
    expect(find.byTooltip(strings.statusUploadRate), findsOneWidget);
    expect(find.byTooltip(strings.statusDownloadRate), findsOneWidget);
    final connection = find.byKey(const ValueKey('status-server'));
    await tester.tap(connection);
    await tester.pumpAndSettle();
    expect(serverEntry.hitTestable(), findsOneWidget);
    expect(find.byTooltip(strings.pluginConnectionInactive), findsOneWidget);
    expect(find.byTooltip(strings.pluginConnectionSettings), findsNothing);
    expect(bridge.status, BridgeStatus.active);
    expect(bridge.runtime.status, RuntimeStatus.disconnected);
    await tester.tap(find.byKey(const ValueKey('navigation-plugins')));
    await tester.pumpAndSettle();
    await tester.tap(
      find.byKey(const ValueKey('plugin-menu-dev.test.account-workspace')),
    );
    await tester.pumpAndSettle();
    expect(
      find.byKey(const ValueKey('settings-dev.test.account-workspace')),
      findsNothing,
    );
    expect(find.text('Plugin server'), findsNothing);
    tester.view.physicalSize = const Size(390, 640);
    await tester.pumpAndSettle();
    expect(connection, findsNothing);
    expect(find.byKey(const ValueKey('status-bandwidth')), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('one consent dialog collects required and optional selections', (
    tester,
  ) async {
    var s = ClientStrings.resolve(const Locale('en'));
    List<String>? selected;
    const permissions = [
      (
        capability: 'host.echo',
        scope: 'self',
        purpose: 'Return a local result\u202e',
        required: true,
      ),
      (
        capability: 'host.status',
        scope: 'self',
        purpose: 'Read status',
        required: true,
      ),
      (
        capability: 'host.event.read',
        scope: 'app:dev.test.source/main',
        purpose: 'Read a selected event',
        required: false,
      ),
    ];
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) {
            return TextButton(
              onPressed: () async {
                selected = await showDialog<List<String>>(
                  context: context,
                  builder: (_) => PluginConsentDialog(
                    plugin: 'dev.test.example',
                    permissions: permissions,
                    lifetimeSeconds: 1800,
                    strings: s,
                    storageHint: s.pluginKeychainSigningRequired,
                  ),
                );
              },
              child: const Text('Open'),
            );
          },
        ),
      ),
    );
    await tester.tap(find.text('Open'));
    await tester.pumpAndSettle();
    expect(find.byType(AlertDialog), findsOneWidget);
    expect(
      tester
          .widgetList<CheckboxListTile>(find.byType(CheckboxListTile))
          .map((tile) => tile.value),
      [true, true, false],
    );
    expect(find.text(s.pluginKeychainSigningRequired), findsOneWidget);
    expect(find.text('Return local results'), findsOneWidget);
    final scope = find.text('Applies to: The main instance of dev.test.source');
    final purpose = find.text(
      r'Plugin’s stated purpose: Return a local result\u{202e}',
    );
    Future<void> tapControl(String key) async {
      final control = find.byKey(ValueKey(key));
      await tester.ensureVisible(control);
      await tester.pumpAndSettle();
      await tester.tap(control);
      await tester.pumpAndSettle();
    }

    expect(scope, findsNothing);
    expect(purpose, findsNothing);
    await tapControl('permission-details-host.event.read');
    expect(scope, findsOneWidget);
    await tapControl('permission-details-host.echo');
    expect(scope, findsNothing);
    expect(purpose, findsOneWidget);
    await tapControl('permission-details-host.echo');
    expect(purpose, findsNothing);
    final approve = find.byKey(const ValueKey('allow-session'));
    await tapControl('permissions-select-all');
    expect(tester.widget<FilledButton>(approve).onPressed, isNotNull);
    expect(
      tester
          .widgetList<CheckboxListTile>(find.byType(CheckboxListTile))
          .every((tile) => tile.value == true),
      isTrue,
    );
    expect(selected, isNull);
    await tapControl('permissions-clear-all');
    expect(
      tester
          .widgetList<CheckboxListTile>(find.byType(CheckboxListTile))
          .every((tile) => tile.value == false),
      isTrue,
    );
    expect(tester.widget<FilledButton>(approve).onPressed, isNull);
    await tester.tap(find.byKey(const ValueKey('permission-host.echo')));
    await tester.pump();
    expect(tester.widget<FilledButton>(approve).onPressed, isNull);
    final statusPermission = find.byKey(
      const ValueKey('permission-host.status'),
    );
    await tester.ensureVisible(statusPermission);
    await tester.pumpAndSettle();
    await tester.tap(statusPermission);
    await tester.pump();
    await tester.tap(approve);
    await tester.pumpAndSettle();
    expect(selected, ['host.echo', 'host.status']);

    s = ClientStrings.resolve(const Locale('zh'));
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(320, 640);
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await tester.tap(find.text('Open'));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(FilledButton, '确认并启用'), findsOneWidget);
    expect(find.widgetWithText(TextButton, '取消'), findsOneWidget);
    expect(find.text('返回本地计算结果'), findsOneWidget);
    expect(find.text('读取应用事件内容'), findsOneWidget);
    expect(find.text('适用范围：应用 dev.test.source 的主实例'), findsNothing);
    await tapControl('permission-details-host.event.read');
    expect(find.text('适用范围：应用 dev.test.source 的主实例'), findsOneWidget);
    final optional = find.byKey(const ValueKey('permission-host.event.read'));
    await tester.ensureVisible(optional);
    await tester.pumpAndSettle();
    expect(optional.hitTestable(), findsOneWidget);
    await tester.tap(optional);
    await tester.pump();
    expect(tester.widget<FilledButton>(approve).onPressed, isNotNull);
    expect(selected, ['host.echo', 'host.status']);
    expect(tester.takeException(), isNull);
    await tester.tap(find.byKey(const ValueKey('deny-session')));
    await tester.pumpAndSettle();
    expect(selected, isNull);
  });

  testWidgets(
    'bottom error notices deduplicate and prioritize manual dismissal',
    (tester) async {
      final strings = ClientStrings.resolve(const Locale('en'));
      final details = List.filled(30, 'Review the plugin operation.').join(' ');
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Builder(
              builder: (context) => Column(
                children: [
                  TextButton(
                    onPressed: () => showClientError(
                      context,
                      strings,
                      'Another failure',
                      presentation: ErrorPresentation.timedToast,
                    ),
                    child: const Text('Another'),
                  ),
                  TextButton(
                    onPressed: () => showClientError(
                      context,
                      strings,
                      'Timed failure',
                      presentation: ErrorPresentation.timedToast,
                    ),
                    child: const Text('Timed'),
                  ),
                  TextButton(
                    onPressed: () => showClientError(
                      context,
                      strings,
                      'Persistent failure\n$details',
                      presentation: ErrorPresentation.dismissibleToast,
                    ),
                    child: const Text('Persistent'),
                  ),
                ],
              ),
            ),
          ),
        ),
      );
      final snackbar = find.byType(SnackBar);
      await tester.tap(find.text('Timed'));
      await tester.pumpAndSettle();
      expect(tester.widget<SnackBar>(snackbar).showCloseIcon, isFalse);
      expect(
        tester.getBottomLeft(snackbar).dy,
        tester.view.physicalSize.height / tester.view.devicePixelRatio,
      );
      await tester.tap(find.text('Another'));
      await tester.tap(find.text('Another'));
      await tester.tap(find.text('Persistent'));
      await tester.pumpAndSettle();
      expect(find.text('3'), findsOneWidget);
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      expect(find.textContaining('Persistent failure'), findsOneWidget);
      expect(find.text('2'), findsOneWidget);
      await tester.pump(const Duration(seconds: 30));
      await tester.pumpAndSettle();
      expect(find.textContaining('Persistent failure'), findsOneWidget);
      final close = find.descendant(
        of: snackbar,
        matching: find.byIcon(Icons.close),
      );
      expect(
        tester.getCenter(close).dx,
        greaterThan(tester.getCenter(snackbar).dx),
      );
      final message = find.text('Persistent failure · $details');
      expect(tester.widget<Text>(message).maxLines, 1);
      expect(tester.widget<Text>(message).softWrap, isFalse);
      final viewport = find.byKey(ValueKey('Persistent failure · $details'));
      final scroll = tester.state<ScrollableState>(
        find.descendant(of: viewport, matching: find.byType(Scrollable)),
      );
      final badge = tester.getCenter(find.text('2'));
      final closePosition = tester.getCenter(close);
      expect(badge.dx, lessThan(tester.getTopLeft(viewport).dx));
      await tester.drag(viewport, const Offset(-180, 0));
      await tester.pumpAndSettle();
      expect(scroll.position.pixels, greaterThan(0));
      expect(tester.getCenter(find.text('2')), badge);
      expect(tester.getCenter(close), closePosition);
      await tester.tap(close);
      await tester.pumpAndSettle();
      expect(find.text('Another failure'), findsOneWidget);
      await tester.pump(const Duration(seconds: 5));
      await tester.pumpAndSettle();
      expect(snackbar, findsNothing);
    },
  );

  testWidgets(
    'permissions and local storage open independently on a narrow screen',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(320, 640);
      tester.platformDispatcher.textScaleFactorTestValue = 2;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final runtime = _PermissionDetailsConnection();
      final bridge = ClientBridge(connection: runtime);
      final plugin = InstalledPlugin(
        'dev.test.example',
        '0.1.1',
        '1' * 64,
        true,
        navigationLabel: 'Workspace',
      );
      bridge.library.items = [plugin];
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      final graphics = find.byWidgetPredicate(
        (widget) => widget is NavigationGraphic && widget.id == plugin.name,
      );
      final menu = find.byKey(ValueKey('plugin-menu-${plugin.name}'));
      await tester.ensureVisible(menu);
      await tester.pumpAndSettle();
      await tester.tap(menu);
      await tester.pumpAndSettle();
      expect(
        find.byKey(ValueKey('hide-plugin-status-${plugin.name}')),
        findsNothing,
      );
      await tester.tap(find.text('About'));
      await tester.pumpAndSettle();
      expect(runtime.aboutDigest, plugin.sha256);
      Finder dialogIcon(IconData icon) => find.descendant(
        of: find.byType(AlertDialog),
        matching: find.byIcon(icon),
      );
      expect(dialogIcon(Icons.info_outline), findsOneWidget);
      expect(find.text('Package name'), findsOneWidget);
      expect(find.text('Author'), findsOneWidget);
      expect(find.text('Source repository'), findsOneWidget);
      for (final value in [
        plugin.name,
        'v0.1.1',
        'Example Team',
        'Example workspace',
      ]) {
        expect(
          find.byWidgetPredicate(
            (view) => view is SelectableText && view.data == value,
          ),
          findsOneWidget,
        );
      }
      expect(
        tester
            .widgetList<NavigationGraphic>(graphics)
            .map((graphic) => graphic.label),
        everyElement('Workspace'),
      );
      expect(
        find.descendant(of: find.byType(AlertDialog), matching: graphics),
        findsOneWidget,
      );
      final repository = find.byKey(const ValueKey('plugin-repository-link'));
      expect(
        find.descendant(
          of: repository,
          matching: find.text('https://git.example.org/team/plugin'),
        ),
        findsOneWidget,
      );
      const launcher = MethodChannel('plugins.flutter.io/url_launcher');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      var opened = 0;
      messenger.setMockMethodCallHandler(launcher, (call) async {
        expect(call.method, 'launch');
        expect(call.arguments['url'], 'https://git.example.org/team/plugin');
        expect(call.arguments['useWebView'], isFalse);
        opened++;
        return true;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(launcher, null));
      await tester.ensureVisible(repository);
      await tester.tap(repository);
      await tester.pumpAndSettle();
      expect(opened, 1);
      expect(find.textContaining('branch='), findsNothing);
      expect(find.textContaining('path='), findsNothing);
      await tester.tap(find.byKey(const ValueKey('plugin-about-close')));
      await tester.pumpAndSettle();

      Future<void> showDetails([String action = 'details']) async {
        await tester.ensureVisible(menu);
        await tester.pumpAndSettle();
        await tester.tap(menu);
        await tester.pumpAndSettle();
        final option = find.byKey(ValueKey('$action-${plugin.name}'));
        if (action == 'storage') {
          expect(
            find.descendant(of: option, matching: find.text('Storage')),
            findsOneWidget,
          );
        }
        await tester.tap(option);
        await tester.pumpAndSettle();
      }

      runtime
        ..repository = null
        ..author = null;
      await showDetails('about');
      expect(find.text('Author'), findsNothing);
      expect(find.text('Source repository'), findsNothing);
      await tester.tap(find.byKey(const ValueKey('plugin-about-close')));
      await tester.pumpAndSettle();

      runtime
        ..dataBytes = 4096
        ..cacheBytes = 3072;
      await showDetails('storage');
      expect(dialogIcon(Icons.storage_outlined), findsOneWidget);
      expect(find.text('Storage'), findsOneWidget);
      expect(find.text('Total'), findsOneWidget);
      expect(find.text('Plugin package'), findsOneWidget);
      final labelX = tester.getTopLeft(find.text('Total')).dx;
      for (final label in ['Plugin package', 'Data', 'Cache']) {
        expect(tester.getTopLeft(find.text(label)).dx, labelX);
      }
      expect(find.text('9 KiB'), findsOneWidget);
      expect(find.text('2 KiB'), findsOneWidget);
      expect(find.text('4 KiB'), findsOneWidget);
      expect(find.text('3 KiB'), findsOneWidget);
      expect(find.text('Use your signed-in account'), findsNothing);
      final confirm = find.byKey(
        const ValueKey('confirm-plugin-storage-clear'),
      );
      Future<void> clear(String kind, {required bool approved}) async {
        final button = find.byKey(ValueKey('clear-plugin-$kind'));
        await tester.ensureVisible(button);
        await tester.tap(button);
        await tester.pumpAndSettle();
        expect(find.textContaining('for ${plugin.name}?'), findsOneWidget);
        await tester.tap(approved ? confirm : find.text('Cancel'));
        await tester.pumpAndSettle();
      }

      await clear('data', approved: false);
      expect(runtime.cleared, isEmpty);
      final clearCache = find.byKey(const ValueKey('clear-plugin-cache'));
      await tester.ensureVisible(clearCache);
      await tester.tap(clearCache);
      await tester.pumpAndSettle();
      expect(confirm, findsNothing);
      expect(runtime.cleared, ['cache']);
      expect(find.text('4 KiB'), findsOneWidget);
      expect(find.text('6 KiB'), findsOneWidget);
      expect(find.text('0 B'), findsOneWidget);
      await clear('data', approved: true);
      expect(runtime.cleared, ['cache', 'data']);
      expect(find.text('0 B'), findsNWidgets(2));
      expect(find.text('2 KiB'), findsNWidgets(2));
      await tester.tap(find.byKey(const ValueKey('plugin-details-close')));
      await tester.pumpAndSettle();
      expect(runtime.storageReads, 1);
      await showDetails();
      expect(find.text('Use your signed-in account'), findsOneWidget);
      expect(dialogIcon(Icons.shield_outlined), findsOneWidget);
      expect(find.byType(PluginConsentDialog), findsOneWidget);
      expect(runtime.reviewedDigest, plugin.sha256);
      final required = find.byKey(
        const ValueKey('permission-client.account.invoke'),
      );
      expect(tester.widget<CheckboxListTile>(required).value, isTrue);
      final scope = find.textContaining('Applies to:');
      expect(scope, findsNothing);
      final expand = find.byKey(
        const ValueKey('permission-details-client.account.invoke'),
      );
      await tester.ensureVisible(expand);
      await tester.tap(expand);
      await tester.pumpAndSettle();
      expect(scope, findsOneWidget);
      await tester.tap(expand);
      await tester.pumpAndSettle();
      expect(scope, findsNothing);
      final revoke = find.byKey(ValueKey('revoke-${plugin.name}'));
      final approve = find.byKey(const ValueKey('allow-session'));
      expect(revoke, findsOneWidget);
      expect(tester.widget<FilledButton>(approve).onPressed, isNotNull);
      await tester.tap(find.byKey(const ValueKey('deny-session')));
      await tester.pumpAndSettle();
      expect(bridge.status, BridgeStatus.disconnected);
      await showDetails();
      expect(tester.widget<CheckboxListTile>(required).value, isTrue);
      await tester.ensureVisible(revoke);
      await tester.pumpAndSettle();
      await tester.tap(revoke);
      await tester.pumpAndSettle();
      expect(runtime.revokedDigest, plugin.sha256);
      await showDetails();
      expect(revoke, findsNothing);
      expect(tester.widget<CheckboxListTile>(required).value, isFalse);
      expect(tester.widget<FilledButton>(approve).onPressed, isNull);
      await tester.tap(find.byKey(const ValueKey('deny-session')));
      await tester.pumpAndSettle();
      await bridge.enable(plugin);
      await tester.pumpAndSettle();
      expect(bridge.isActive(plugin), isTrue);
      runtime
        ..dataBytes = 4096
        ..cacheBytes = 2048;
      await showDetails('storage');
      expect(tester.widget<TextButton>(clearCache).onPressed, isNull);
      expect(
        tester
            .widget<TextButton>(find.byKey(const ValueKey('clear-plugin-data')))
            .onPressed,
        isNull,
      );
      expect(runtime.cleared, ['cache', 'data']);
      expect(runtime.storageReads, 2);
      await tester.tap(find.byKey(const ValueKey('plugin-details-close')));
      await tester.pumpAndSettle();
      await bridge.stop();
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'failed secure consent shows the CLI error and keeps the plugin library open',
    (tester) async {
      mockKeyboardPresence(false);
      final runtime = _PermissionDetailsConnection()
        ..capabilities = {'widget.echo', 'plugin.library', 'plugin.approvals'};
      final bridge = ClientBridge(connection: runtime);
      final plugin = InstalledPlugin(
        'dev.test.example',
        '0.1.1',
        '1' * 64,
        true,
      );
      bridge.library.items = [plugin];
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await bridge.enable(plugin, review: true);
      await tester.pumpAndSettle();
      final remember = find.widgetWithText(
        CheckboxListTile,
        ClientStrings.resolve(const Locale('en')).permissionRemember,
      );
      expect(tester.widget<CheckboxListTile>(remember).value, isTrue);
      bool checked(String capability) => tester
          .widget<CheckboxListTile>(
            find.byKey(ValueKey('permission-$capability')),
          )
          .value!;
      expect(checked('client.account.invoke'), isTrue);
      expect(checked('client.camera.capture'), isFalse);
      await tester.tap(find.byKey(const ValueKey('allow-session')));
      await tester.pumpAndSettle();
      expect(runtime.status, RuntimeStatus.ready);
      expect(bridge.pendingConsent, isNull);
      expect(bridge.view, isNull);
      expect(
        find.descendant(
          of: find.byType(AlertDialog),
          matching: find.textContaining('gui_permission_state_unconfirmed'),
        ),
        findsOneWidget,
      );
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'checking a running plugin preserves it until confirmation and its replacement requires consent',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(360, 740);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final runtime = _PermissionDetailsConnection();
      final bridge = ClientBridge(connection: runtime);
      final plugin = InstalledPlugin(
        'dev.test.example',
        '0.1.1',
        '1' * 64,
        true,
      );
      bridge.library.items = [plugin];
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await bridge.enable(plugin);
      await tester.pumpAndSettle();
      expect(bridge.isActive(plugin), isTrue);
      Future<void> check() async {
        await tester.tap(find.byKey(ValueKey('plugin-menu-${plugin.name}')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(ValueKey('check-update-${plugin.name}')));
        await tester.pumpAndSettle();
        expect(runtime.checkedDigest, plugin.sha256);
        if (runtime.unsupportedRepository) {
          expect(
            find.text(
              'Automatic updates are unavailable for this repository host.',
            ),
            findsOneWidget,
          );
        } else {
          expect(
            find.text('https://github.com/example/plugin#release=widget'),
            findsOneWidget,
          );
        }
      }

      runtime.unsupportedRepository = true;
      await check();
      expect(bridge.library.hasUpdate(plugin), isFalse);
      await tester.tap(find.text('Close'));
      await tester.pumpAndSettle();
      runtime.unsupportedRepository = false;
      await check();
      expect(bridge.library.hasUpdate(plugin), isTrue);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(runtime.updatedDigest, isNull);
      expect(bridge.isActive(plugin), isTrue);
      await check();
      await tester.tap(find.byKey(const ValueKey('confirm-plugin-update')));
      await tester.pumpAndSettle();
      expect(runtime.updatedDigest, '2' * 64);
      expect(bridge.library.items.single.sha256, runtime.updatedDigest);
      expect(bridge.library.hasUpdate(plugin), isFalse);
      expect(bridge.library.hasUpdate(bridge.library.items.single), isFalse);
      expect(runtime.reviewedDigest, runtime.updatedDigest);
      expect(bridge.status, BridgeStatus.consent);
      expect(find.byType(PluginConsentDialog), findsOneWidget);
      expect(find.text('Plugin updated'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('deny-session')));
      await tester.pumpAndSettle();
      expect(bridge.isActive(bridge.library.items.single), isFalse);
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );
}

class _PublicProfileRuntime extends TestServerRuntime {
  _PublicProfileRuntime() {
    status = RuntimeStatus.unavailable;
  }

  @override
  bool get supportsServerProfiles => true;

  @override
  bool get serverProfileAvailable => true;

  @override
  Future<Map<String, dynamic>> requestServerProfile(
    Uint8List profile, {
    String? expectedOrigin,
    required bool discoverServices,
  }) async {
    final reply = await request(
      'server_profile',
      {
        'bytes': profile.length,
        'expectedOrigin': ?expectedOrigin,
        if (discoverServices) 'discoverServices': true,
      },
      body: [profile],
    );
    return reply..remove('sequence');
  }
}

class _PermissionDetailsConnection extends CliConnection {
  _PermissionDetailsConnection() {
    status = RuntimeStatus.ready;
    capabilities = {'widget.echo', 'plugin.library'};
  }

  int cacheBytes = 0;
  int dataBytes = 0;
  int storageReads = 0;
  final cleared = <String>[];
  String? reviewedDigest;
  String? revokedDigest;
  String? aboutDigest;
  String? author = 'Example Team';
  String? repository = 'https://git.example.org/team/plugin';
  bool unsupportedRepository = false;
  String? checkedDigest;
  String? updatedDigest;

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    void Function(PluginProgress)? onProgress,
  }) async {
    switch (operation) {
      case 'plugin_check_update':
        checkedDigest = fields['sha256'] as String;
        if (unsupportedRepository) {
          return {
            'sequence': 1,
            'status': 'plugin_update_unsupported_repository',
          };
        }
        return {
          'sequence': 1,
          'status': 'plugin_update_available',
          'sha256': '2' * 64,
          'tag': 'plugin-widget-v0.1.1',
          'version': '0.1.1',
          'repository': 'https://github.com/example/plugin#release=widget',
        };
      case 'plugin_update':
        expect(fields['sha256'], checkedDigest);
        updatedDigest = fields['candidate'] as String;
        return {'sequence': 2, 'status': 'plugin_changed'};
      case 'plugin_about':
        aboutDigest = fields['sha256'] as String;
        return {
          'sequence': 1,
          'status': 'plugin_about',
          'name': 'dev.test.example',
          'version': '0.1.1',
          'author': author,
          'description': 'Example workspace',
          'repository': repository,
        };
      case 'plugin_storage':
      case 'plugin_clear_storage':
        if (operation == 'plugin_storage') {
          storageReads++;
        } else {
          final kind = fields['kind'] as String;
          cleared.add(kind);
          if (kind == 'data') {
            dataBytes = 0;
          } else {
            cacheBytes = 0;
          }
        }
        return {
          'sequence': 1,
          'status': 'plugin_storage',
          'packageBytes': 2048,
          'dataBytes': dataBytes,
          'cacheBytes': cacheBytes,
        };
      case 'close':
        return {'sequence': 2, 'status': 'ready'};
      case 'plugin_enable':
        if (fields['review'] != true) {
          expect(updatedDigest, isNull);
          return {
            'sequence': 1,
            'status': 'view',
            'widgetId': 1,
            'plugin': 'dev.test.example',
            'revision': 1,
            'lifetimeSeconds': 300,
            'view': {'text': 'Original plugin', 'actions': <dynamic>[]},
          };
        }
        expect(fields['review'], true);
        reviewedDigest = fields['sha256'] as String;
        final canRemember = capabilities.contains('plugin.approvals');
        return {
          'sequence': 2,
          'status': 'consent',
          'widgetId': 2,
          'plugin': 'dev.test.example',
          'permissions': [
            {
              'capability': 'client.account.invoke',
              'scope': 'self',
              'purpose': 'Use the signed-in account',
              'required': true,
            },
            {
              'capability': 'client.camera.capture',
              'scope': 'self',
              'purpose': 'Use the camera',
              'required': false,
            },
          ],
          'confirmationSeconds': 60,
          'lifetimeSeconds': 1800,
          if (canRemember) 'canRemember': true,
          if (canRemember && revokedDigest == null) 'remembered': true,
          'granted': [if (revokedDigest == null) 'client.account.invoke'],
        };
      case 'consent':
        if (fields['remember'] == true) {
          expect(fields['selected'], ['client.account.invoke']);
          throw const CliOperationError('gui_permission_state_unconfirmed');
        }
        expect(fields['selected'], isNull);
        return {
          'sequence': 3,
          'status': 'declined',
          'widgetId': fields['widgetId'],
        };
      case 'plugin_revoke':
        revokedDigest = fields['sha256'] as String;
        return {'sequence': 4, 'status': 'plugin_changed'};
      case 'plugin_list':
        return {
          'sequence': 5,
          'status': 'plugin_list',
          'plugins': [
            {
              'name': 'dev.test.example',
              'version': '0.1.1',
              'sha256': updatedDigest ?? revokedDigest,
              'canEnable': true,
              'navigationLabel': null,
              'navigationLabels': null,
              'badgeOrder': null,
              'serverConnection': false,
            },
          ],
        };
      default:
        throw StateError(operation);
    }
  }
}
