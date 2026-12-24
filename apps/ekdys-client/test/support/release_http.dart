import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

class TestReleaseHeaders extends Fake implements HttpHeaders {
  final values = <String, String>{};
  @override
  void set(String name, Object value, {bool preserveHeaderCase = false}) {
    values[name] = value.toString();
  }

  @override
  String? value(String name) => values[name];
}

class TestReleaseResponse extends Fake implements HttpClientResponse {
  TestReleaseResponse(this.statusCode, this.body, {this.contentLength = -1});
  @override
  final int statusCode;
  @override
  final int contentLength;
  final Stream<List<int>> body;
  @override
  final headers = TestReleaseHeaders();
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

class TestReleaseRequest extends Fake implements HttpClientRequest {
  TestReleaseRequest(this.response);
  final TestReleaseResponse response;
  bool sent = false;
  int aborts = 0;
  final _done = Completer<HttpClientResponse>();
  @override
  Future<HttpClientResponse> get done => _done.future;
  @override
  void abort([Object? exception, StackTrace? stackTrace]) {
    aborts++;
    _done.completeError(exception ?? StateError('aborted'), stackTrace);
  }

  @override
  final headers = TestReleaseHeaders();
  @override
  bool followRedirects = true;
  @override
  Future<HttpClientResponse> close() {
    sent = true;
    _done.complete(response);
    return done;
  }
}

class TestReleaseClient extends Fake implements HttpClient {
  TestReleaseClient(this.responses);
  final List<TestReleaseResponse> responses;
  final urls = <Uri>[];
  final requests = <TestReleaseRequest>[];
  int closes = 0;
  bool get closed => closes != 0;
  final connecting = Completer<void>();
  Completer<void>? connected;
  @override
  bool autoUncompress = true;
  @override
  Duration? connectionTimeout;
  @override
  Future<HttpClientRequest> getUrl(Uri url) async {
    urls.add(url);
    final request = TestReleaseRequest(responses[requests.length]);
    requests.add(request);
    if (!connecting.isCompleted) connecting.complete();
    await connected?.future;
    return request;
  }

  @override
  void close({bool force = false}) => closes++;
}
