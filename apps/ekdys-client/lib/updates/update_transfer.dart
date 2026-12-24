import 'dart:async';

import 'package:flutter/foundation.dart';

import '../platform/update_files.dart';
import 'release_asset.dart';
import 'release_download.dart';
import 'verified_asset.dart';

enum UpdateTransferStage {
  idle,
  downloading,
  paused,
  verifying,
  cancelling,
  ready,
  installing,
  opening,
  saving,
}

enum UpdateTransferNotice {
  opened,
  saved,
  installed,
  cancelled,
  failed,
  cleanupFailed,
  permissionRequired,
  installCancelled,
  installFailed,
  openFailed,
  saveFailed,
}

/// One verified package at a time for the client and its bundled CLI.
class ClientUpdateTransfer extends ChangeNotifier {
  ClientUpdateTransfer({this._files = const UpdateFiles()});
  final UpdateFiles _files;

  UpdateTransferStage _stage = UpdateTransferStage.idle;
  UpdateTransferNotice? _notice;
  ReleaseAsset? _asset;
  int _received = 0;
  final _rateClock = Stopwatch();
  Timer? _rateTimer;
  int _bytesPerSecond = 0;
  bool _closed = false;
  ReleaseDownload? _download;
  UpdateCandidate? _candidate;
  Completer<void>? _releasing;

  UpdateTransferStage get stage => _stage;
  UpdateTransferNotice? get notice => _notice;
  ReleaseAsset? get asset => _asset;
  int get received => _received;
  int get bytesPerSecond => _bytesPerSecond;
  bool get active => _stage != UpdateTransferStage.idle;
  bool supportsInstall(ReleaseAsset asset) => _files.supportsInstall(asset);

  void _update(UpdateTransferStage stage, [UpdateTransferNotice? notice]) {
    if (stage != UpdateTransferStage.downloading) _stopRate();
    _stage = stage;
    _notice = notice;
    if (!_closed) notifyListeners();
  }

  void clearNotice() {
    if (!active && _notice != null) _update(UpdateTransferStage.idle);
  }

  void _startRate() {
    var previousBytes = _received;
    _rateClock
      ..reset()
      ..start();
    _rateTimer = Timer.periodic(const Duration(seconds: 1), (_) {
      final elapsed = _rateClock.elapsedMicroseconds;
      final bytes = _received;
      final rate =
          (bytes - previousBytes) *
          Duration.microsecondsPerSecond ~/
          (elapsed > 0 ? elapsed : 1);
      previousBytes = bytes;
      _rateClock.reset();
      if (_bytesPerSecond == rate) return;
      _bytesPerSecond = rate;
      notifyListeners();
    });
  }

  void _stopRate() {
    _rateTimer?.cancel();
    _rateTimer = null;
    _rateClock.stop();
    _bytesPerSecond = 0;
  }

  Future<void> start(ReleaseAsset asset, {VoidCallback? onVerified}) async {
    if (_closed || active) return;
    final download = _download = ReleaseDownload();
    _asset = asset;
    _received = 0;
    _startRate();
    _update(UpdateTransferStage.downloading);
    late final UpdateCandidate candidate;
    try {
      await download.download(asset, (input) async {
        candidate = _candidate = await _files.create(
          asset,
          download.checkActive,
        );
        final clock = Stopwatch()..start();
        await candidate.write(input, (bytes) {
          final firstChunk = _received == 0;
          _received = bytes;
          if (_stage == UpdateTransferStage.paused) return;
          if (firstChunk ||
              bytes == asset.bytes ||
              clock.elapsedMilliseconds >= 100) {
            clock.reset();
            _update(
              bytes == asset.bytes
                  ? UpdateTransferStage.verifying
                  : UpdateTransferStage.downloading,
            );
          }
        }, download.checkActive);
      });
      download.checkActive();
    } on ReleaseCleanupException {
      await _finish(UpdateTransferNotice.cleanupFailed);
      return;
    } catch (_) {
      await _finish(
        download.cancelled
            ? UpdateTransferNotice.cancelled
            : UpdateTransferNotice.failed,
      );
      return;
    }
    _download = null;
    _update(UpdateTransferStage.ready);
    // A ready listener can cancel or claim this candidate synchronously.
    if (!_closed &&
        _stage == UpdateTransferStage.ready &&
        _candidate == candidate) {
      onVerified?.call();
    }
  }

  void pause() {
    if (_stage != UpdateTransferStage.downloading) return;
    _download?.pause();
    _update(UpdateTransferStage.paused);
  }

  void resume() {
    if (_stage != UpdateTransferStage.paused) return;
    _download?.resume();
    if (_received != _asset?.bytes) _startRate();
    _update(
      _received == _asset?.bytes
          ? UpdateTransferStage.verifying
          : UpdateTransferStage.downloading,
    );
  }

  Future<void> cancel() {
    final pending = _releasing;
    if (pending != null) return pending.future;
    final ready = _stage == UpdateTransferStage.ready;
    if (!ready && _download == null) return Future.value();
    final cancellation = _releasing = Completer<void>();
    _download?.cancel();
    _update(UpdateTransferStage.cancelling);
    // A pending download closes its own stream and writer before cleanup.
    if (ready) unawaited(_finish(UpdateTransferNotice.cancelled));
    return cancellation.future;
  }

  Future<void> save() {
    final previous = _notice;
    return _handoff(
      UpdateTransferStage.saving,
      UpdateTransferNotice.saveFailed,
      (candidate) async {
        if (await candidate.save(() => !_closed)) {
          await _finish(UpdateTransferNotice.saved);
        } else {
          await _keepCandidate(previous);
        }
      },
    );
  }

  Future<void> install() => _handoff(
    UpdateTransferStage.installing,
    UpdateTransferNotice.installFailed,
    (candidate) async {
      switch (await candidate.install()) {
        case UpdateInstallResult.installed:
          await _finish(UpdateTransferNotice.installed);
        case UpdateInstallResult.permissionRequired:
          await _keepCandidate(UpdateTransferNotice.permissionRequired);
        case UpdateInstallResult.cancelled:
          await _keepCandidate(UpdateTransferNotice.installCancelled);
        case UpdateInstallResult.deferred:
          await _keepCandidate();
      }
    },
  );

  Future<void> openPackage() => _handoff(
    UpdateTransferStage.opening,
    UpdateTransferNotice.openFailed,
    (candidate) async {
      if (await candidate.open(() => !_closed)) {
        await _finish(UpdateTransferNotice.opened);
      } else {
        await _keepCandidate(UpdateTransferNotice.openFailed);
      }
    },
  );

  Future<void> _handoff(
    UpdateTransferStage stage,
    UpdateTransferNotice failure,
    Future<void> Function(UpdateCandidate) deliver,
  ) async {
    final candidate = _candidate;
    final asset = _asset;
    if (_closed ||
        _stage != UpdateTransferStage.ready ||
        candidate == null ||
        asset == null) {
      return;
    }
    if (stage == UpdateTransferStage.installing && !supportsInstall(asset)) {
      return;
    }
    if (stage == UpdateTransferStage.opening && supportsInstall(asset)) return;
    _update(stage);
    if (_closed) {
      await _finish(UpdateTransferNotice.cancelled);
      return;
    }
    try {
      await deliver(candidate);
    } on UpdateIntegrityException {
      await _finish(UpdateTransferNotice.failed);
    } catch (_) {
      await _keepCandidate(failure);
    }
  }

  Future<void> _keepCandidate([UpdateTransferNotice? notice]) async {
    if (_closed) {
      await _finish(notice ?? UpdateTransferNotice.cancelled);
    } else {
      _update(UpdateTransferStage.ready, notice);
    }
  }

  Future<void> _finish(UpdateTransferNotice notice) async {
    final released = _releasing ??= Completer<void>();
    _download = null;
    final candidate = _candidate;
    _candidate = null;
    try {
      await candidate?.release();
    } catch (_) {
      notice = UpdateTransferNotice.cleanupFailed;
    }
    _asset = null;
    _received = 0;
    _releasing = null;
    _update(UpdateTransferStage.idle, notice);
    released.complete();
  }

  Future<void> close() {
    _closed = true;
    _stopRate();
    return cancel();
  }

  @override
  void dispose() {
    unawaited(close());
    super.dispose();
  }
}
