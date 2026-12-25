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

/// Only the visible progress control needs byte updates. The tray and the
/// version panel listen to [ClientUpdateTransfer] for changes of stage.
final class _DownloadProgress extends ChangeNotifier {
  int received = 0;

  void record(int bytes) {
    if (bytes == received) return;
    received = bytes;
    notifyListeners();
  }
}

/// One verified package at a time for the client and its bundled CLI.
class ClientUpdateTransfer extends ChangeNotifier {
  ClientUpdateTransfer({this._files = const UpdateFiles()});
  final UpdateFiles _files;

  UpdateTransferStage _stage = UpdateTransferStage.idle;
  UpdateTransferNotice? _notice;
  ReleaseAsset? _asset;
  final _progress = _DownloadProgress();
  bool _closed = false;
  ReleaseDownload? _download;
  UpdateCandidate? _candidate;
  Completer<void>? _releasing;

  UpdateTransferStage get stage => _stage;
  UpdateTransferNotice? get notice => _notice;
  ReleaseAsset? get asset => _asset;
  Listenable get progress => _progress;
  int get received => _progress.received;
  bool get active => _stage != UpdateTransferStage.idle;
  bool supportsInstall(ReleaseAsset asset) => _files.supportsInstall(asset);

  void _update(UpdateTransferStage stage, [UpdateTransferNotice? notice]) {
    _stage = stage;
    _notice = notice;
    if (!_closed) notifyListeners();
  }

  void clearNotice() {
    if (!active && _notice != null) _update(UpdateTransferStage.idle);
  }

  Future<void> start(ReleaseAsset asset, {VoidCallback? onVerified}) async {
    if (_closed || active) return;
    final download = _download = ReleaseDownload();
    _asset = asset;
    _update(UpdateTransferStage.downloading);
    late final UpdateCandidate candidate;
    try {
      await download.download(asset, (input) async {
        candidate = _candidate = await _files.create(
          asset,
          download.checkActive,
        );
        await candidate.write(input, (bytes) {
          _progress.record(bytes);
          if (bytes == asset.bytes &&
              _stage == UpdateTransferStage.downloading) {
            _update(UpdateTransferStage.verifying);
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
    _update(
      received == _asset?.bytes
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
    _progress.received = 0;
    _releasing = null;
    _update(UpdateTransferStage.idle, notice);
    released.complete();
  }

  Future<void> close() {
    _closed = true;
    return cancel();
  }

  @override
  void dispose() {
    unawaited(close());
    _progress.dispose();
    super.dispose();
  }
}
