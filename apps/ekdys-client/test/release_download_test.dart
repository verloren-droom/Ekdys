import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:ekdys_client/build_info.dart';
import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/updates/client_updates.dart';
import 'package:ekdys_client/updates/release_download.dart';
import 'package:ekdys_client/updates/update_files.dart';
import 'package:ekdys_client/updates/update_transfer.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:ekdys_client/widgets/settings/settings_panel.dart';
import 'package:ekdys_client/widgets/settings/version_panel.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'support/keyboard.dart';
import 'support/update_release.dart';
import 'support/widget_screenshots.dart';

class _Headers extends Fake implements HttpHeaders {
  final values = <String, String>{};
  @override
  void set(String name, Object value, {bool preserveHeaderCase = false}) {
    values[name] = value.toString();
  }

  @override
  String? value(String name) => values[name];
}

class _Response extends Fake implements HttpClientResponse {
  _Response(this.statusCode, this.body, {this.contentLength = -1});
  @override
  final int statusCode;
  @override
  final int contentLength;
  final Stream<List<int>> body;
  @override
  final headers = _Headers();
  @override
  StreamSubscription<List<int>> listen(
    void Function(List<int>)? onData, {
    Function? onError,
    void Function()? onDone,
    bool? cancelOnError,
  }) => body.listen(
    onData,
    onError: onError,
    onDone: onDone,
    cancelOnError: cancelOnError,
  );
}

class _Request extends Fake implements HttpClientRequest {
  _Request(this.response);
  final _Response response;
  @override
  final headers = _Headers();
  @override
  bool followRedirects = true;
  @override
  Future<HttpClientResponse> close() async => response;
}

class _Client extends Fake implements HttpClient {
  _Client(this.responses);
  final List<_Response> responses;
  final urls = <Uri>[];
  final requests = <_Request>[];
  bool closed = false;
  @override
  bool autoUncompress = true;
  @override
  Duration? connectionTimeout;
  @override
  Future<HttpClientRequest> getUrl(Uri url) async {
    urls.add(url);
    final request = _Request(responses[requests.length]);
    requests.add(request);
    return request;
  }

  @override
  void close({bool force = false}) => closed = true;
}

void main() {
  if (screenshotDirectory.isNotEmpty) ScreenshotTestBinding();
  setUpAll(loadClientLanguages);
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

  testWidgets(
    'inline download supports pause and cancel and opens the verified desktop package',
    (tester) async {
      mockKeyboardPresence(false);
      await loadScreenshotFonts(tester);
      final size = 25 * 1024 * 1024;
      var releaseSize = size;
      var releaseDigest = 'a' * 64;
      final body = StreamController<List<int>>();
      final client = _Client([
        _Response(200, body.stream, contentLength: size),
        _Response(200, Stream.value(bytes), contentLength: bytes.length),
      ]);
      File? openedPackage;
      File? extractedFile;
      final transfer = ClientUpdateTransfer(
        temporaryDirectory: () async => directory,
        openPackage: (file) async {
          expect(await file.readAsBytes(), bytes);
          extractedFile = await File('${file.parent.path}/extracted').create();
          openedPackage = file;
          return true;
        },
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
      final preferences = PresentationPreferences();
      addTearDown(updates.dispose);
      addTearDown(themes.dispose);
      addTearDown(preferences.dispose);
      final strings = ClientStrings.resolve(const Locale('zh'));
      final screenshot = GlobalKey();
      final config = ClientThemeConfig(
        fontFamily: screenshotDirectory.isNotEmpty ? 'Preview' : null,
      );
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
      await waitFor(() => transfer.bytesPerSecond > 0);
      expect(details, findsOneWidget);
      expect(find.text('64% · 16.0 / 25.0 MiB'), findsOneWidget);
      expect(find.textContaining(RegExp(r'MiB/s$')), findsOneWidget);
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
      expect(transfer.bytesPerSecond, 0);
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
        temporaryDirectory: () async => directory,
        supportsInstall: (_) => true,
        install: (file) async {
          expect(file.path, endsWith('/ekdys-0.2.0-android-arm64.apk'));
          expect(await file.readAsBytes(), bytes);
          installerCalled = true;
          return UpdateInstallResult.cancelled;
        },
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
        final client = _Client([
          _Response(200, Stream.value(bytes), contentLength: bytes.length),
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
      temporaryDirectory: () async => directory,
      supportsInstall: (_) => true,
      install: (candidate) async {
        expect(await candidate.readAsBytes(), bytes);
        return switch (++installs) {
          1 => UpdateInstallResult.deferred,
          2 => UpdateInstallResult.permissionRequired,
          _ => UpdateInstallResult.installed,
        };
      },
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
      createHttpClient: (_) => _Client([
        _Response(200, Stream.value(response), contentLength: bytes.length),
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

  test('release metadata rejects encoded bodies before reading and accepts identity', () async {
    final service = ClientUpdates();
    addTearDown(service.dispose);
    for (final encoded in [true, false]) {
      var listened = false;
      final body = Stream<List<int>>.multi((out) {
        listened = true;
        out.add(utf8.encode('[]'));
        out.close();
      });
      final response = _Response(200, body);
      if (encoded) {
        response.headers.set(HttpHeaders.contentEncodingHeader, 'gzip');
      }
      final client = _Client([response]);
      await HttpOverrides.runZoned(
        () => service.check(const ClientBuildInfo(version: '0.1.1')),
        createHttpClient: (_) => client,
      );
      expect(
        service.status,
        encoded ? UpdateStatus.failed : UpdateStatus.unavailable,
      );
      expect(listened, !encoded);
      expect(client.autoUncompress, isFalse);
      expect(
        client.requests.single.headers.value(HttpHeaders.acceptEncodingHeader),
        'identity',
      );
      expect(client.closed, isTrue);
    }
  });

  test(
    'asset transport uses fixed API, one approved redirect and identity bytes',
    () async {
      final redirect = _Response(302, const Stream.empty());
      redirect.headers.set(
        HttpHeaders.locationHeader,
        'https://release-assets.githubusercontent.com/asset?token=synthetic',
      );
      final client = _Client([
        redirect,
        _Response(200, Stream.value(bytes), contentLength: bytes.length),
      ]);
      await HttpOverrides.runZoned(
        () => ReleaseDownload().download(asset, candidate, (_) {}),
        createHttpClient: (_) => client,
      );
      expect(await candidate.readAsBytes(), bytes);
      expect(
        client.urls.first.toString(),
        'https://api.github.com/repos/verloren-droom/Ekdys/releases/assets/42',
      );
      expect(client.urls.last.host, 'release-assets.githubusercontent.com');
      expect(client.closed, isTrue);
      expect(client.autoUncompress, isFalse);
      for (final request in client.requests) {
        expect(request.followRedirects, isFalse);
        expect(
          request.headers.value(HttpHeaders.acceptEncodingHeader),
          'identity',
        );
      }
    },
  );

  test('foreign redirects, repeated redirects, encoded bodies and cancel fail closed', () async {
    final foreign = _Response(302, const Stream.empty());
    foreign.headers.set(
      HttpHeaders.locationHeader,
      'https://attacker.invalid/a',
    );
    final first = _Response(302, const Stream.empty());
    first.headers.set(
      HttpHeaders.locationHeader,
      'https://release-assets.githubusercontent.com/a',
    );
    final encoded = _Response(200, Stream.value(bytes));
    encoded.headers.set(HttpHeaders.contentEncodingHeader, 'gzip');
    for (final responses in [
      [foreign],
      [first, _Response(302, const Stream.empty())],
      [encoded],
      [_Response(200, Stream.value(bytes), contentLength: bytes.length + 1)],
    ]) {
      final client = _Client(responses);
      await expectLater(
        HttpOverrides.runZoned(
          () => ReleaseDownload().download(asset, candidate, (_) {}),
          createHttpClient: (_) => client,
        ),
        throwsFormatException,
      );
      expect(await candidate.exists(), isFalse);
      expect(client.closed, isTrue);
      expect(client.urls.length, lessThanOrEqualTo(2));
    }
    final client = _Client([_Response(200, Stream.value(bytes))]);
    final download = ReleaseDownload();
    await expectLater(
      HttpOverrides.runZoned(
        () => download.download(asset, candidate, (_) => download.cancel()),
        createHttpClient: (_) => client,
      ),
      throwsStateError,
    );
    expect(download.cancelled, isTrue);
    expect(await candidate.exists(), isFalse);
    expect(client.closed, isTrue);
  });
}
