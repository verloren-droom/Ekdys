import 'dart:async';

import '../platform/release_http.dart';
import 'release_asset.dart';

final class ReleaseCleanupException implements Exception {
  const ReleaseCleanupException();
}

/// A single transfer. Preparation, pauses and final writes share one deadline.
final class ReleaseDownload {
  ReleaseHttp? _http;
  Completer<void>? _pause;
  bool _started = false;
  bool _cancelled = false;
  bool _expired = false;

  bool get cancelled => _cancelled;

  void pause() {
    if (!_cancelled && !_expired) _pause ??= Completer<void>();
  }

  void resume() {
    final pause = _pause;
    _pause = null;
    pause?.complete();
  }

  void cancel() {
    _cancelled = true;
    _interrupt();
  }

  void _interrupt() {
    resume();
    // download() joins the same cleanup before the candidate can be released.
    _http?.close().ignore();
  }

  void checkActive() {
    if (_expired) throw TimeoutException('client_download_timeout');
    if (_cancelled) throw StateError('client_download_cancelled');
  }

  Future<void> _waitForResume() async {
    while (_pause != null) {
      await _pause!.future;
    }
  }

  Stream<List<int>> _chunks(ReleaseAsset asset) async* {
    if (_pause != null) await _waitForResume();
    checkActive();
    final http = _http = ReleaseHttp(
      connectionTimeout: const Duration(seconds: 15),
    );
    final body = await http.asset(asset);
    while (true) {
      if (_pause != null) await _waitForResume();
      checkActive();
      if (!await body.moveNext()) break;
      if (_pause != null) await _waitForResume();
      checkActive();
      yield body.current;
    }
    checkActive();
  }

  Future<void> download(
    ReleaseAsset asset,
    Future<void> Function(Stream<List<int>>) write,
  ) async {
    if (_started) throw StateError('client_download_closed');
    _started = true;
    checkActive();
    final deadline = Timer(const Duration(minutes: 5), () {
      _expired = true;
      _interrupt();
    });
    try {
      await write(_chunks(asset));
      checkActive();
    } finally {
      deadline.cancel();
      try {
        await _http?.close();
      } catch (_) {
        throw const ReleaseCleanupException();
      }
    }
  }
}
