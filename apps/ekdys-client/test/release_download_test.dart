import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:ekdys_client/build_info.dart';
import 'package:ekdys_client/updates/client_updates.dart';
import 'package:ekdys_client/updates/release_download.dart';
import 'package:flutter_test/flutter_test.dart';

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
  late Directory directory;
  late File candidate;
  final bytes = utf8.encode('synthetic release transport');
  final asset = ReleaseAsset(
    id: 42,
    name: 'Ekdys-macos-arm64.zip',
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
