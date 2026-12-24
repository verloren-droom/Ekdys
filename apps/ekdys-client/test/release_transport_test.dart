import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:ekdys_client/build_info.dart';
import 'package:ekdys_client/platform/update_files.dart';
import 'package:ekdys_client/updates/client_updates.dart';
import 'package:ekdys_client/updates/release_download.dart';
import 'package:ekdys_client/updates/update_transfer.dart';
import 'package:flutter_test/flutter_test.dart';

import 'support/release_http.dart';

void main() {
  late Directory directory;
  late File candidate;
  final bytes = utf8.encode('synthetic release transport');
  final asset = ReleaseAsset(
    id: 42,
    name: 'ekdys-0.2.0-macos-arm64.dmg',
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

  const build = ClientBuildInfo(version: '0.1.1');

  Future<void> downloadToFile(
    ReleaseDownload download, {
    void Function(int)? onProgress,
  }) => download.download(
    asset,
    (input) => writeVerifiedAsset(
      input,
      candidate,
      asset,
      onProgress ?? (_) {},
      checkActive: download.checkActive,
    ),
  );

  test('closing discovery aborts a late connection without sending', () async {
    final service = ClientUpdates();
    final client = TestReleaseClient([
      TestReleaseResponse(200, Stream.value(utf8.encode('[]'))),
    ])..connected = Completer<void>();
    final checking = HttpOverrides.runZoned(
      () => service.check(build),
      createHttpClient: (_) => client,
    );
    await client.connecting.future;
    service.dispose();
    client.connected!.complete();
    await checking;
    expect(client.requests.single.sent, isFalse);
    expect(client.requests.single.aborts, 1);
    expect(client.closes, 1);
  });

  test('a failed response cleanup still releases the temporary file', () async {
    final transfer = ClientUpdateTransfer(
      files: UpdateFiles(temporaryDirectory: () async => directory),
    );
    addTearDown(transfer.dispose);
    final listening = Completer<void>();
    final body = StreamController<List<int>>(
      onListen: listening.complete,
      onCancel: () async => throw StateError('close failed'),
    );
    final client = TestReleaseClient([TestReleaseResponse(200, body.stream)]);
    final started = HttpOverrides.runZoned(
      () => transfer.start(asset),
      createHttpClient: (_) => client,
    );
    await listening.future;
    await transfer.cancel();
    await started;
    expect(transfer.notice, UpdateTransferNotice.cleanupFailed);
    expect(transfer.active, isFalse);
    expect(
      await Directory.fromUri(directory.uri.resolve('ekdys-updates/'))
          .list()
          .isEmpty,
      isTrue,
    );
  });

  test('a single download cannot be claimed by a second writer', () async {
    final download = ReleaseDownload();
    final release = Completer<void>();
    final started = download.download(asset, (_) => release.future);
    await expectLater(download.download(asset, (_) async {}), throwsStateError);
    release.complete();
    await started;
  });

  test(
    'closing from the checking listener prevents discovery from starting',
    () async {
      var attempts = 0;
      final service = ClientUpdates(
        fetch: () async {
          attempts++;
          return '[]';
        },
      );
      addTearDown(service.dispose);
      service.addListener(service.close);
      await service.check(build);
      await service.check(build);
      expect(attempts, 0);
    },
  );

  testWidgets('a paused transfer expires without starting an HTTP request', (
    tester,
  ) async {
    final download = ReleaseDownload()..pause();
    final client = TestReleaseClient([
      TestReleaseResponse(200, Stream.value(bytes)),
    ]);
    final completed = expectLater(
      HttpOverrides.runZoned(
        () => download.download(asset, (input) => input.drain<void>()),
        createHttpClient: (_) => client,
      ),
      throwsA(isA<TimeoutException>()),
    );
    await tester.pump();
    await tester.pump(const Duration(minutes: 5));
    await completed;
    expect(client.urls, isEmpty);
  });

  test('closing mid-redirect cannot send the second request', () async {
    final closing = Completer<void>();
    final released = Completer<void>();
    final redirect = StreamController<List<int>>(
      onCancel: () {
        closing.complete();
        return released.future;
      },
    );
    final response = TestReleaseResponse(302, redirect.stream);
    response.headers.set(
      HttpHeaders.locationHeader,
      'https://release-assets.githubusercontent.com/asset',
    );
    final client = TestReleaseClient([
      response,
      TestReleaseResponse(200, Stream.value(bytes)),
    ]);
    final download = ReleaseDownload();
    final completed = expectLater(
      HttpOverrides.runZoned(
        () => downloadToFile(download),
        createHttpClient: (_) => client,
      ),
      throwsStateError,
    );
    await closing.future;
    download.cancel();
    released.complete();
    await completed;
    await redirect.close();
    expect(client.urls, hasLength(1));
    expect(client.closes, 1);
    expect(await candidate.exists(), isFalse);
  });

  test('exit and repeated cancellation wait for the response and release only this candidate', () async {
    final transfer = ClientUpdateTransfer(
      files: UpdateFiles(temporaryDirectory: () async => directory),
    );
    addTearDown(transfer.dispose);
    final root = await Directory.fromUri(
      directory.uri.resolve('ekdys-updates/'),
    ).create();
    final other = await root.createTemp('another-');
    final reading = Completer<void>();
    final release = Completer<void>();
    final body = StreamController<List<int>>(
      onListen: reading.complete,
      onCancel: () => release.future,
    );
    final client = TestReleaseClient([TestReleaseResponse(200, body.stream)]);
    final started = HttpOverrides.runZoned(
      () => transfer.start(asset),
      createHttpClient: (_) => client,
    );
    await reading.future;
    final cancelled = transfer.cancel();
    final closing = transfer.close();
    expect(closing, same(cancelled));
    await Future<void>.delayed(Duration.zero);
    expect(transfer.stage, UpdateTransferStage.cancelling);
    expect(client.closes, 1);
    release.complete();
    await closing;
    expect(transfer.active, isFalse);
    expect(transfer.notice, UpdateTransferNotice.cancelled);
    expect((await root.list().single).path, other.path);
    await started;
    await body.close();
    await transfer.start(asset);
    expect(transfer.active, isFalse);
  });

  testWidgets('expired discovery cannot send or replace a later check', (
    tester,
  ) async {
    final service = ClientUpdates();
    addTearDown(service.dispose);
    final late = TestReleaseClient([
      TestReleaseResponse(200, Stream.value(utf8.encode('[]'))),
    ])..connected = Completer<void>();
    final checking = HttpOverrides.runZoned(
      () => service.check(build),
      createHttpClient: (_) => late,
    );
    await tester.pump(const Duration(seconds: 10));
    await checking;
    expect(service.status, UpdateStatus.failed);
    final current = TestReleaseClient([
      TestReleaseResponse(404, const Stream.empty()),
    ]);
    await HttpOverrides.runZoned(
      () => service.check(build),
      createHttpClient: (_) => current,
    );
    late.connected!.complete();
    await tester.pump();
    expect(late.requests.single.sent, isFalse);
    expect(late.requests.single.aborts, 1);
    expect(late.closes, 1);
    expect(current.closes, 1);
    expect(service.status, UpdateStatus.unavailable);
  });

  test(
    'cancellation joins pending preparation and skips directory creation',
    () async {
      final temporary = Completer<Directory>();
      final transfer = ClientUpdateTransfer(
        files: UpdateFiles(temporaryDirectory: () => temporary.future),
      );
      addTearDown(transfer.dispose);
      final started = transfer.start(asset);
      var finished = 0;
      final first = transfer.cancel();
      final second = transfer.cancel();
      first.then((_) => finished++);
      second.then((_) => finished++);
      await Future<void>.delayed(Duration.zero);
      final early = finished;
      temporary.complete(directory);
      await Future.wait([first, second, started]);
      expect(early, 0);
      expect(finished, 2);
      expect(transfer.notice, UpdateTransferNotice.cancelled);
      expect(await directory.list().isEmpty, isTrue);
    },
  );

  test(
    'a cancelled late connection cannot send or announce a package',
    () async {
      final transfer = ClientUpdateTransfer(
        files: UpdateFiles(temporaryDirectory: () async => directory),
      );
      addTearDown(transfer.dispose);
      final client = TestReleaseClient([
        TestReleaseResponse(200, Stream.value(bytes)),
      ])..connected = Completer<void>();
      var notifications = 0;
      final started = HttpOverrides.runZoned(
        () => transfer.start(asset, onVerified: () => notifications++),
        createHttpClient: (_) => client,
      );
      await client.connecting.future;
      final stopping = transfer.cancel();
      client.connected!.complete();
      await stopping;
      final atCompletion = transfer.stage;
      await started;
      expect(client.requests.single.sent, isFalse);
      expect(client.requests.single.aborts, 1);
      expect(client.closes, 1);
      expect(notifications, 0);
      expect(atCompletion, UpdateTransferStage.idle);
      expect(transfer.notice, UpdateTransferNotice.cancelled);
      expect(
        await Directory('${directory.path}/ekdys-updates').list().isEmpty,
        isTrue,
      );
    },
  );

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
      final response = TestReleaseResponse(200, body);
      if (encoded) {
        response.headers.set(HttpHeaders.contentEncodingHeader, 'gzip');
      }
      final client = TestReleaseClient([response]);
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
      final redirect = TestReleaseResponse(302, const Stream.empty());
      redirect.headers.set(
        HttpHeaders.locationHeader,
        'https://release-assets.githubusercontent.com/asset?token=synthetic',
      );
      final client = TestReleaseClient([
        redirect,
        TestReleaseResponse(
          200,
          Stream.value(bytes),
          contentLength: bytes.length,
        ),
      ]);
      await HttpOverrides.runZoned(
        () => downloadToFile(ReleaseDownload()),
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
    final foreign = TestReleaseResponse(302, const Stream.empty());
    foreign.headers.set(
      HttpHeaders.locationHeader,
      'https://attacker.invalid/a',
    );
    final first = TestReleaseResponse(302, const Stream.empty());
    first.headers.set(
      HttpHeaders.locationHeader,
      'https://release-assets.githubusercontent.com/a',
    );
    final encoded = TestReleaseResponse(200, Stream.value(bytes));
    encoded.headers.set(HttpHeaders.contentEncodingHeader, 'gzip');
    for (final responses in [
      [foreign],
      [first, TestReleaseResponse(302, const Stream.empty())],
      [encoded],
      [
        TestReleaseResponse(
          200,
          Stream.value(bytes),
          contentLength: bytes.length + 1,
        ),
      ],
    ]) {
      final client = TestReleaseClient(responses);
      await expectLater(
        HttpOverrides.runZoned(
          () => downloadToFile(ReleaseDownload()),
          createHttpClient: (_) => client,
        ),
        throwsFormatException,
      );
      expect(await candidate.exists(), isFalse);
      expect(client.closed, isTrue);
      expect(client.urls.length, lessThanOrEqualTo(2));
    }
    final client = TestReleaseClient([
      TestReleaseResponse(200, Stream.value(bytes)),
    ]);
    final download = ReleaseDownload();
    await expectLater(
      HttpOverrides.runZoned(
        () => downloadToFile(download, onProgress: (_) => download.cancel()),
        createHttpClient: (_) => client,
      ),
      throwsStateError,
    );
    expect(download.cancelled, isTrue);
    expect(await candidate.exists(), isFalse);
    expect(client.closed, isTrue);
  });
}
