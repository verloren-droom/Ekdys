import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/build_info.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/platform/update_files.dart';
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/updates/client_updates.dart';
import 'package:ekdys_client/updates/update_transfer.dart';
import 'package:ekdys_client/updates/verified_asset.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:ekdys_client/widgets/settings/settings_panel.dart';
import 'package:ekdys_client/widgets/settings/version_panel.dart';
import 'package:flutter/services.dart'
    show MethodCall, MethodChannel, PlatformException, StandardMethodCodec;
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';
import 'support/keyboard.dart';
import 'support/release_http.dart';
import 'support/update_release.dart';
import 'support/widget_screenshots.dart';

void main() {
  if (screenshotDirectory.isNotEmpty) ScreenshotTestBinding();
  late Directory directory;
  late File candidate;
  final bytes = utf8.encode('synthetic release transport');
  final asset = ReleaseAsset(
    id: 42,
    name: 'Ekdys-macos-arm64.dmg',
    bytes: bytes.length,
    sha256: sha256.convert(bytes).toString(),
  );
  setUp(() async {
    final base = Directory('../../.cache/client-checks/download-tests');
    await base.create(recursive: true);
    directory = await base.createTemp('transport-');
    candidate = File('${directory.path}/${asset.name}');
  });
  tearDown(() => directory.delete(recursive: true));

  testWidgets('unobserved downloads do not wake for progress', (tester) async {
    final temporary = Completer<Directory>();
    final transfer = ClientUpdateTransfer(
      files: UpdateFiles(temporaryDirectory: () => temporary.future),
    );
    addTearDown(transfer.dispose);
    var ticks = 0;
    final started = runZoned(
      () => transfer.start(
        ReleaseAsset(
          id: 42,
          name: 'ekdys-0.2.0-macos-arm64.dmg',
          bytes: bytes.length,
          sha256: asset.sha256,
        ),
      ),
      zoneSpecification: ZoneSpecification(
        createPeriodicTimer: (self, parent, zone, delay, callback) =>
            parent.createPeriodicTimer(zone, delay, (timer) {
              ticks++;
              callback(timer);
            }),
        createTimer: (self, parent, zone, delay, callback) =>
            parent.createTimer(zone, delay, () {
              ticks++;
              callback();
            }),
      ),
    );
    await tester.pump(const Duration(minutes: 1));
    expect(transfer.stage, UpdateTransferStage.downloading);
    final cancelled = transfer.cancel();
    temporary.complete(directory);
    await cancelled;
    await started;
    expect(ticks, 0);
  });

  for (final quit in [false, true]) {
    testWidgets(
      'tray waits for transfer cleanup before ${quit ? "quit" : "suspension"}',
      (tester) async {
        const desktop = MethodChannel('app.ekdys/desktop');
        const paths = MethodChannel('plugins.flutter.io/path_provider');
        const codec = StandardMethodCodec();
        final messenger =
            TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
        final methods = <String>[];
        final temporary = Completer<String>();
        messenger.setMockMethodCallHandler(desktop, (call) async {
          methods.add(call.method);
          return call.method == 'configure' ? true : null;
        });
        messenger.setMockMethodCallHandler(paths, (call) async {
          if (call.method == 'getTemporaryDirectory') return temporary.future;
          return null;
        });
        addTearDown(() {
          messenger.setMockMethodCallHandler(desktop, null);
          messenger.setMockMethodCallHandler(paths, null);
        });
        Future<Object?> request(MethodCall call) async {
          final reply = Completer<Object?>();
          await messenger.handlePlatformMessage(
            desktop.name,
            codec.encodeMethodCall(call),
            (data) => reply.complete(codec.decodeEnvelope(data!)),
          );
          return reply.future;
        }

        await tester.pumpWidget(EkdysClient(bridge: ClientBridge()));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('navigation-settings')));
        await tester.pumpAndSettle();
        final transfer = tester
            .widget<SettingsPanel>(find.byType(SettingsPanel))
            .updates
            .transfer;
        final started = transfer.start(
          ReleaseAsset(
            id: 42,
            name: 'ekdys-0.2.0-macos-arm64.dmg',
            bytes: bytes.length,
            sha256: asset.sha256,
          ),
        );
        final hidden = await request(const MethodCall('prepareForTray'));
        expect(hidden, 'hide');
        final done = quit
            ? request(const MethodCall('action', 'quit'))
            : transfer.cancel();
        await tester.pump();
        expect(transfer.stage, UpdateTransferStage.cancelling);
        expect(methods, isNot(contains('suspendHidden')));
        expect(methods, isNot(contains('quit')));
        temporary.complete(directory.path);
        await done;
        await started;
        await tester.pump();
        expect(transfer.stage, UpdateTransferStage.idle);
        expect(methods.where((m) => m == 'quit' || m == 'suspendHidden'), [
          quit ? 'quit' : 'suspendHidden',
        ]);
        await tester.pumpWidget(const SizedBox.shrink());
      },
    );
  }

  testWidgets(
    'inline download supports pause and cancel and opens the verified desktop package',
    (tester) async {
      mockKeyboardPresence(false);
      await loadScreenshotFonts(tester);
      final size = 25 * 1024 * 1024;
      var releaseSize = size;
      var releaseDigest = 'a' * 64;
      final body = StreamController<List<int>>();
      final client = TestReleaseClient([
        TestReleaseResponse(200, body.stream, contentLength: size),
        TestReleaseResponse(
          200,
          Stream.value(bytes),
          contentLength: bytes.length,
        ),
      ]);
      File? openedPackage;
      File? extractedFile;
      final transfer = ClientUpdateTransfer(
        files: UpdateFiles(
          temporaryDirectory: () async => directory,
          openPackage: (file) async {
            expect(await file.readAsBytes(), bytes);
            extractedFile = await File('${file.parent.path}/extracted')
                .create();
            openedPackage = file;
            return true;
          },
        ),
      );
      final updates = fixtureClientUpdates(
        transfer: transfer,
        fetch: () async => jsonEncode([
          {
            'tag_name': 'v0.2.0',
            'draft': false,
            'prerelease': false,
            'assets': [
              {
                'id': 42,
                'name': 'ekdys-0.2.0-macos-arm64.dmg',
                'size': releaseSize,
                'digest': 'sha256:$releaseDigest',
                'state': 'uploaded',
              },
            ],
          },
        ]),
      );
      final themes = ThemeLibrary();
      final stages = <UpdateTransferStage>[];
      transfer.addListener(() => stages.add(transfer.stage));
      final preferences = PresentationPreferences();
      addTearDown(updates.dispose);
      addTearDown(themes.dispose);
      addTearDown(preferences.dispose);
      final strings = ClientStrings.resolve(const Locale('zh'));
      final screenshot = GlobalKey();
      final config = ThemeDocument.read({
        'name': 'Preview',
        'fontFamily': screenshotDirectory.isNotEmpty ? 'Preview' : null,
      });
      final info = Future.value(
        const ClientBuildInfo(
          version: '0.1.1',
          target: 'aarch64-apple-darwin',
          cli: CliBuildInfo(
            version: '0.1.1',
            target: 'aarch64-apple-darwin',
            flavor: 'reference',
            sha256: {},
          ),
        ),
      );
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(960, 620);
      tester.platformDispatcher.platformBrightnessTestValue = Brightness.dark;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.platformDispatcher.clearPlatformBrightnessTestValue);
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
                    buildInfo: info,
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
      final clientRow = find.byKey(const ValueKey('client-version-row'));

      await tester.runAsync(() async {
        await HttpOverrides.runZoned(() async {
          await tester.tap(check);
          await tester.pumpAndSettle();
          expect(find.byType(AlertDialog), findsOneWidget);
          await tester.tap(find.text(strings.prepareUpdate));
          await tester.pumpAndSettle();
          body.add(Uint8List(16 * 1024 * 1024));
        }, createHttpClient: (_) => client);
      });

      Future<void> waitFor(bool Function() condition) async {
        await tester.runAsync(() async {
          final clock = Stopwatch()..start();
          while (!condition() && clock.elapsed < const Duration(seconds: 3)) {
            await Future<void>.delayed(const Duration(milliseconds: 20));
          }
        });
        expect(
          condition(),
          isTrue,
          reason:
              '${transfer.stage} ${transfer.notice} ${transfer.received} bytes',
        );
        await tester.pumpAndSettle();
      }

      await waitFor(() => transfer.received == 16 * 1024 * 1024);
      expect(stages, [UpdateTransferStage.downloading]);
      expect(find.byType(AlertDialog), findsNothing);
      expect(check, findsOneWidget);
      final progress = find.byKey(const ValueKey('client-update-transfer'));
      final progressBar = find.descendant(
        of: progress,
        matching: find.byType(LinearProgressIndicator),
      );
      expect(tester.widget<LinearProgressIndicator>(progressBar).value, 0.64);
      expect(tester.getRect(progressBar).left, tester.getRect(clientRow).left);
      expect(
        tester.getRect(progressBar).right,
        tester.getRect(clientRow).right,
      );
      expect(
        tester.getTopLeft(progress).dy,
        greaterThan(tester.getBottomLeft(check).dy),
      );
      expect(tester.getSize(progress).height, lessThanOrEqualTo(36));
      final toggle = find.byKey(const ValueKey('update-progress-toggle'));
      final details = find.byKey(const ValueKey('update-progress-details'));
      final pause = find.byTooltip(strings.pauseUpdateDownload);
      final cancel = find.byTooltip(strings.cancelUpdateDownload);
      expect(details, findsNothing);
      expect(pause, findsNothing);
      expect(cancel, findsNothing);
      expect(find.textContaining('64%'), findsNothing);
      await captureWidgetScreenshot(
        tester,
        screenshot,
        'update-below-button-collapsed',
      );

      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(details, findsOneWidget);
      expect(find.text('64% · 16.0 / 25.0 MiB'), findsOneWidget);
      expect(find.text('0 B/s'), findsOneWidget);
      expect(stages, [UpdateTransferStage.downloading]);
      expect(tester.getRect(cancel).left - tester.getRect(pause).right, 4);
      expect(tester.getSize(pause).width, greaterThanOrEqualTo(44));
      expect(tester.getSize(cancel).width, greaterThanOrEqualTo(44));
      await captureWidgetScreenshot(
        tester,
        screenshot,
        'update-below-button-expanded',
      );

      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(details, findsNothing);
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      await tester.tap(pause);
      await tester.pumpAndSettle();
      tester.view.physicalSize = const Size(360, 720);
      tester.platformDispatcher.platformBrightnessTestValue = Brightness.light;
      await tester.pumpAndSettle();
      await tester.ensureVisible(progress);
      await tester.pumpAndSettle();
      expect(tester.getRect(progressBar).left, tester.getRect(clientRow).left);
      expect(
        tester.getRect(progressBar).right,
        tester.getRect(clientRow).right,
      );
      await tester.runAsync(() async {
        body.add(Uint8List(4 * 1024 * 1024));
        await Future<void>.delayed(const Duration(milliseconds: 120));
      });
      expect(transfer.received, 16 * 1024 * 1024);
      expect(find.text(strings.downloadPausedShort), findsOneWidget);
      final resume = find.byTooltip(strings.resumeUpdateDownload);
      expect(tester.getRect(cancel).left - tester.getRect(resume).right, 4);
      expect(find.textContaining(RegExp(r'B/s$')), findsNothing);
      await captureWidgetScreenshot(
        tester,
        screenshot,
        'update-below-button-narrow-paused',
      );

      await tester.tap(resume);
      await waitFor(() => transfer.received == 20 * 1024 * 1024);
      expect(tester.widget<LinearProgressIndicator>(progressBar).value, 0.8);
      await tester.tap(
        find.descendant(
          of: progress,
          matching: find.byTooltip(strings.cancelUpdateDownload),
        ),
      );
      await waitFor(() => transfer.notice == UpdateTransferNotice.cancelled);
      expect(stages, [
        UpdateTransferStage.downloading,
        UpdateTransferStage.paused,
        UpdateTransferStage.downloading,
        UpdateTransferStage.cancelling,
        UpdateTransferStage.idle,
      ]);
      expect(check, findsOneWidget);
      expect(progress, findsNothing);
      expect(find.byType(SnackBar), findsNothing);
      await tester.runAsync(() async {
        await body.close();
        expect(
          await Directory('${directory.path}/ekdys-updates').list().isEmpty,
          isTrue,
        );
      });
      expect(client.closed, isTrue);

      releaseSize = bytes.length;
      releaseDigest = sha256.convert(bytes).toString();
      await tester.runAsync(() async {
        await HttpOverrides.runZoned(() async {
          await tester.ensureVisible(check);
          await tester.tap(check);
          await tester.pumpAndSettle();
          await tester.tap(find.text(strings.prepareUpdate));
          await tester.pumpAndSettle();
        }, createHttpClient: (_) => client);
      });
      await waitFor(() => transfer.notice == UpdateTransferNotice.opened);
      expect(find.byType(AlertDialog), findsNothing);
      expect(find.text(strings.saveUpdate), findsNothing);
      expect(
        find.descendant(
          of: find.byType(SnackBar),
          matching: find.text(strings.updateArchiveOpened),
        ),
        findsOneWidget,
      );
      expect(openedPackage?.path, endsWith('/ekdys-0.2.0-macos-arm64.dmg'));
      expect(check, findsOneWidget);
      await tester.runAsync(() async {
        expect(await openedPackage!.exists(), isTrue);
        expect(await extractedFile!.exists(), isTrue);
      });
      await captureWidgetScreenshot(
        tester,
        screenshot,
        'update-download-complete',
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'Android hands the verified APK directly to the system installer',
    (tester) async {
      var installerCalled = false;
      final transfer = ClientUpdateTransfer(
        files: UpdateFiles(
          temporaryDirectory: () async => directory,
          supportsInstall: (_) => true,
          install: (file, asset) async {
            expect(asset.bytes, bytes.length);
            expect(file.path, endsWith('/ekdys-0.2.0-android-arm64.apk'));
            expect(await file.readAsBytes(), bytes);
            installerCalled = true;
            return UpdateInstallResult.cancelled;
          },
        ),
      );
      final updates = fixtureClientUpdates(
        transfer: transfer,
        fetch: () async => jsonEncode([
          {
            'tag_name': 'v0.2.0',
            'draft': false,
            'prerelease': false,
            'assets': [
              {
                'id': 42,
                'name': 'ekdys-0.2.0-android-arm64.apk',
                'size': bytes.length,
                'digest': 'sha256:${sha256.convert(bytes)}',
                'state': 'uploaded',
              },
            ],
          },
        ]),
      );
      addTearDown(updates.dispose);
      final strings = ClientStrings.resolve(const Locale('zh'));
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: VersionPanel(
              strings: strings,
              info: Future.value(
                const ClientBuildInfo(
                  version: '0.1.1',
                  target: 'aarch64-linux-android',
                ),
              ),
              updates: updates,
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final check = find.byKey(const ValueKey('check-updates'));
      await tester.runAsync(() async {
        final client = TestReleaseClient([
          TestReleaseResponse(
            200,
            Stream.value(bytes),
            contentLength: bytes.length,
          ),
        ]);
        await HttpOverrides.runZoned(() async {
          await tester.tap(check);
          await tester.pumpAndSettle();
          expect(installerCalled, isFalse);
          await tester.tap(find.text(strings.downloadAndInstall));
          await tester.pumpAndSettle();
          final timer = Stopwatch()..start();
          while (transfer.notice != UpdateTransferNotice.installCancelled &&
              timer.elapsed < const Duration(seconds: 3)) {
            await Future<void>.delayed(const Duration(milliseconds: 20));
          }
          expect(installerCalled, isTrue);
        }, createHttpClient: (_) => client);
      });
      await tester.pumpAndSettle();
      expect(find.byType(AlertDialog), findsNothing);
      expect(transfer.notice, UpdateTransferNotice.installCancelled);
      expect(find.text(strings.updateNow), findsOneWidget);
      await tester.runAsync(transfer.cancel);
      await tester.pumpAndSettle();
    },
  );

  test('only verified Android packages reach installation, and permission can be retried', () async {
    var installs = 0;
    var verifiedDownloads = 0;
    final transfer = ClientUpdateTransfer(
      files: UpdateFiles(
        temporaryDirectory: () async => directory,
        supportsInstall: (_) => true,
        install: (candidate, asset) async {
          expect(asset.sha256, sha256.convert(bytes).toString());
          expect(await candidate.readAsBytes(), bytes);
          return switch (++installs) {
            1 => UpdateInstallResult.deferred,
            2 => UpdateInstallResult.permissionRequired,
            _ => UpdateInstallResult.installed,
          };
        },
      ),
    );
    addTearDown(transfer.dispose);
    Future<void> start(List<int> response) => HttpOverrides.runZoned(
      () => transfer.start(
        ReleaseAsset(
          id: 42,
          name: 'ekdys-0.2.0-android-arm64.apk',
          bytes: bytes.length,
          sha256: sha256.convert(bytes).toString(),
        ),
        onVerified: () => verifiedDownloads++,
      ),
      createHttpClient: (_) => TestReleaseClient([
        TestReleaseResponse(
          200,
          Stream.value(response),
          contentLength: bytes.length,
        ),
      ]),
    );
    await start(Uint8List(bytes.length));
    expect(transfer.notice, UpdateTransferNotice.failed);
    expect(installs, 0);
    expect(verifiedDownloads, 0);
    await start(bytes);
    expect(installs, 0);
    expect(transfer.notice, isNull);
    expect(transfer.stage, UpdateTransferStage.ready);
    await transfer.install();
    expect(transfer.notice, isNull);
    expect(transfer.stage, UpdateTransferStage.ready);
    await transfer.install();
    expect(transfer.notice, UpdateTransferNotice.permissionRequired);
    expect(transfer.stage, UpdateTransferStage.ready);
    await transfer.install();
    expect(installs, 3);
    expect(verifiedDownloads, 1);
    expect(transfer.notice, UpdateTransferNotice.installed);
    expect(transfer.active, isFalse);
    expect(
      await Directory('${directory.path}/ekdys-updates').list().isEmpty,
      isTrue,
    );
  });

  test(
    'a package inside the temporary download tree cannot be its own export',
    () async {
      final source = await directory.createTemp('candidate-');
      final input = File.fromUri(source.uri.resolve('original.dmg'));
      await input.writeAsBytes(bytes);
      final nested = await source.createTemp('child-');
      for (final file in [
        input,
        File.fromUri(nested.uri.resolve('saved.dmg')),
      ]) {
        await expectLater(
          exportUpdateFile(input, file, asset, () => true),
          throwsA(isA<FileSystemException>()),
        );
      }
      if (!Platform.isWindows) {
        final alias = await Link.fromUri(directory.uri.resolve('alias'))
            .create(nested.absolute.path);
        await expectLater(
          exportUpdateFile(
            input,
            File('${alias.path}/inside.dmg'),
            asset,
            () => true,
          ),
          throwsA(isA<FileSystemException>()),
        );
      }
      expect(await input.readAsBytes(), bytes);
      expect(await nested.list().isEmpty, isTrue);
      final sibling = await Directory('${source.path}-other').create();
      final saved = File.fromUri(sibling.uri.resolve('saved.dmg'));
      expect(await exportUpdateFile(input, saved, asset, () => true), isTrue);
      expect(await saved.readAsBytes(), bytes);
    },
  );

  test('a ready listener can retire a package before notification', () async {
    final transfer = ClientUpdateTransfer(
      files: UpdateFiles(temporaryDirectory: () async => directory),
    );
    addTearDown(transfer.dispose);
    late Future<void> cancellation;
    final stages = <UpdateTransferStage>[];
    transfer.addListener(() {
      stages.add(transfer.stage);
      if (transfer.stage == UpdateTransferStage.ready) {
        cancellation = transfer.cancel();
      }
    });
    final package = ReleaseAsset(
      id: asset.id,
      name: 'ekdys-0.2.0-macos-arm64.dmg',
      bytes: asset.bytes,
      sha256: asset.sha256,
    );
    var notifications = 0;
    await HttpOverrides.runZoned(
      () => transfer.start(package, onVerified: () => notifications++),
      createHttpClient: (_) =>
          TestReleaseClient([TestReleaseResponse(200, Stream.value(bytes))]),
    );
    await cancellation;
    expect(stages, [
      UpdateTransferStage.downloading,
      UpdateTransferStage.verifying,
      UpdateTransferStage.ready,
      UpdateTransferStage.cancelling,
      UpdateTransferStage.idle,
    ]);
    expect(notifications, 0);
    expect(transfer.notice, UpdateTransferNotice.cancelled);
    expect(transfer.active, isFalse);
    expect(
      await Directory('${directory.path}/ekdys-updates').list().isEmpty,
      isTrue,
    );
  });

  test(
    'a failed destination can be retried, an evicted cache cannot',
    () async {
      final output = File.fromUri(directory.uri.resolve('saved.dmg'));
      File? input;
      final transfer = ClientUpdateTransfer(
        files: UpdateFiles(
          temporaryDirectory: () async => directory,
          save: (file, item, active) {
            input = file;
            if (!output.existsSync()) {
              throw const FileSystemException('destination');
            }
            return exportUpdateFile(file, output, item, active);
          },
        ),
      );
      addTearDown(transfer.dispose);
      final package = ReleaseAsset(
        id: asset.id,
        name: 'ekdys-0.2.0-macos-arm64.dmg',
        bytes: asset.bytes,
        sha256: asset.sha256,
      );
      await HttpOverrides.runZoned(
        () => transfer.start(package),
        createHttpClient: (_) =>
            TestReleaseClient([TestReleaseResponse(200, Stream.value(bytes))]),
      );
      await transfer.save();
      expect(transfer.stage, UpdateTransferStage.ready);
      expect(transfer.notice, UpdateTransferNotice.saveFailed);
      expect(await input!.readAsBytes(), bytes);
      await output.writeAsString('previous');
      await input!.parent.delete(recursive: true);
      await transfer.save();
      expect(transfer.stage, UpdateTransferStage.idle);
      expect(transfer.notice, UpdateTransferNotice.failed);
      expect(await output.readAsString(), 'previous');
    },
  );

  for (final operation in ['save', 'open', 'install']) {
    test(
      'a changed update is discarded before $operation can be retried',
      () async {
        final original = File.fromUri(directory.uri.resolve('saved.dmg'));
        await original.writeAsString('previous');
        var opened = false;
        const channel = MethodChannel('app.ekdys/client');
        final messenger =
            TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
        final calls = <Object?>[];
        messenger.setMockMethodCallHandler(channel, (call) async {
          calls.add(call.arguments);
          throw PlatformException(code: 'update_integrity');
        });
        addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
        final transfer = ClientUpdateTransfer(
          files: UpdateFiles(
            temporaryDirectory: () async => directory,
            supportsInstall: (_) => operation == 'install',
            save: (file, item, active) =>
                exportUpdateFile(file, original, item, active),
            openPackage: (_) async => opened = true,
          ),
        );
        addTearDown(transfer.dispose);
        final package = ReleaseAsset(
          id: 42,
          name: 'ekdys-0.2.0-android-arm64.apk',
          bytes: bytes.length,
          sha256: asset.sha256,
        );
        await HttpOverrides.runZoned(
          () => transfer.start(package),
          createHttpClient: (_) => TestReleaseClient([
            TestReleaseResponse(200, Stream.value(bytes)),
          ]),
        );
        expect(transfer.stage, UpdateTransferStage.ready);
        final source = await directory
            .list(recursive: true)
            .where((entry) => entry.path.endsWith(package.name))
            .single;
        await File(source.path).writeAsBytes(Uint8List(bytes.length));
        final perform = switch (operation) {
          'save' => transfer.save,
          'open' => transfer.openPackage,
          _ => transfer.install,
        };
        await perform();
        await perform();
        expect(transfer.stage, UpdateTransferStage.idle);
        expect(transfer.notice, UpdateTransferNotice.failed);
        expect(transfer.asset, isNull);
        expect(await source.exists(), isFalse);
        expect(await original.readAsString(), 'previous');
        expect(opened, isFalse);
        expect(calls, [
          if (operation == 'install')
            {
              'path': source.path,
              'bytes': bytes.length,
              'sha256': asset.sha256,
            },
        ]);
      },
    );
  }

  test(
    'missing, shortened and extended input never replace a selected file',
    () async {
      final folder = await directory.createTemp('input-');
      final source = File.fromUri(folder.uri.resolve('package'));
      await candidate.writeAsString('original');
      for (final size in [-1, bytes.length - 1, bytes.length + 1]) {
        if (size >= 0) await source.writeAsBytes(Uint8List(size));
        await expectLater(
          exportUpdateFile(source, candidate, asset, () => true),
          throwsA(isA<UpdateIntegrityException>()),
        );
        expect(await candidate.readAsString(), 'original');
        expect(directory.listSync(), hasLength(2));
      }
    },
  );
}
