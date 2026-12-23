import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:path_provider/path_provider.dart';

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
  ClientUpdateTransfer({
    Future<Directory> Function()? temporaryDirectory,
    Future<bool> Function(File, ReleaseAsset, bool Function())? save,
    Future<bool> Function(File)? openPackage,
    Future<UpdateInstallResult> Function(File, ReleaseAsset)? install,
    bool Function(ReleaseAsset)? supportsInstall,
  }) : _temporaryDirectory = temporaryDirectory ?? getTemporaryDirectory,
       _save = save ?? saveUpdateFile,
       _openPackage = openPackage ?? openUpdatePackage,
       _install = install ?? installUpdateFile,
       _supportsInstall = supportsInstall ?? canInstallUpdate;

  final Future<Directory> Function() _temporaryDirectory;
  final Future<bool> Function(File, ReleaseAsset, bool Function()) _save;
  final Future<bool> Function(File) _openPackage;
  final Future<UpdateInstallResult> Function(File, ReleaseAsset) _install;
  final bool Function(ReleaseAsset) _supportsInstall;

  UpdateTransferStage _stage = UpdateTransferStage.idle;
  UpdateTransferNotice? _notice;
  ReleaseAsset? _asset;
  int _received = 0;
  final _rateClock = Stopwatch();
  Timer? _rateTimer;
  int _bytesPerSecond = 0;
  bool _disposed = false;
  ReleaseDownload? _download;
  Directory? _directory;
  File? _candidate;

  UpdateTransferStage get stage => _stage;
  UpdateTransferNotice? get notice => _notice;
  ReleaseAsset? get asset => _asset;
  int get received => _received;
  int get bytesPerSecond => _bytesPerSecond;
  bool get active => _stage != UpdateTransferStage.idle;
  bool supportsInstall(ReleaseAsset asset) => _supportsInstall(asset);

  void _update(UpdateTransferStage stage, [UpdateTransferNotice? notice]) {
    if (stage != UpdateTransferStage.downloading) _stopRate();
    _stage = stage;
    _notice = notice;
    if (!_disposed) notifyListeners();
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
    if (_disposed || active) return;
    final download = _download = ReleaseDownload();
    _asset = asset;
    _received = 0;
    _startRate();
    _update(UpdateTransferStage.downloading);
    final File candidate;
    try {
      if (!RegExp(r'^ekdys-[a-z0-9.-]+$').hasMatch(asset.name)) {
        throw const FormatException('client_download_name');
      }
      final temporary = await _temporaryDirectory();
      final root = Directory('${temporary.path}/ekdys-updates');
      await root.create(recursive: true);
      final directory = _directory = await root.createTemp('ekdys-update-');
      candidate = File('${directory.path}/${asset.name}');
      final clock = Stopwatch()..start();
      await download.download(asset, candidate, (bytes) {
        if (download.cancelled || _disposed) return;
        final firstChunk = _received == 0;
        _received = bytes;
        if (firstChunk ||
            bytes == asset.bytes ||
            clock.elapsedMilliseconds >= 100) {
          clock.reset();
          if (_stage != UpdateTransferStage.paused) {
            _update(
              bytes == asset.bytes
                  ? UpdateTransferStage.verifying
                  : UpdateTransferStage.downloading,
            );
          }
        }
      });
      if (download.cancelled || _disposed) {
        await _finish(UpdateTransferNotice.cancelled);
        return;
      }
      _candidate = candidate;
      _download = null;
      _update(UpdateTransferStage.ready);
    } catch (_) {
      await _finish(
        download.cancelled
            ? UpdateTransferNotice.cancelled
            : UpdateTransferNotice.failed,
      );
      return;
    } finally {
      if (identical(_download, download)) _download = null;
    }
    // A ready listener can cancel or claim this candidate synchronously.
    // Deliver the notification before start completes, outside download cleanup.
    if (!_disposed &&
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

  Future<void> cancel() async {
    switch (_stage) {
      case UpdateTransferStage.downloading:
      case UpdateTransferStage.paused:
      case UpdateTransferStage.verifying:
        _download?.cancel();
        _update(UpdateTransferStage.cancelling);
      case UpdateTransferStage.ready:
        _update(UpdateTransferStage.cancelling);
        await _finish(UpdateTransferNotice.cancelled);
      default:
        break;
    }
  }

  Future<void> save() async {
    final candidate = _candidate;
    final asset = _asset;
    if (_stage != UpdateTransferStage.ready ||
        candidate == null ||
        asset == null) {
      return;
    }
    final previous = _notice;
    _update(UpdateTransferStage.saving);
    try {
      final saved = await _save(
        candidate,
        asset,
        () => !_disposed && _candidate == candidate,
      );
      if (saved || _disposed) {
        await _finish(
          saved ? UpdateTransferNotice.saved : UpdateTransferNotice.cancelled,
        );
      } else {
        _update(UpdateTransferStage.ready, previous);
      }
    } on UpdateIntegrityException {
      await _finish(UpdateTransferNotice.failed);
    } catch (_) {
      await _keepCandidate(UpdateTransferNotice.saveFailed);
    }
  }

  Future<void> install() async {
    final candidate = _candidate;
    final asset = _asset;
    if (_stage != UpdateTransferStage.ready ||
        candidate == null ||
        asset == null ||
        !supportsInstall(asset)) {
      return;
    }
    _update(UpdateTransferStage.installing);
    try {
      if (_disposed) {
        await _finish(UpdateTransferNotice.cancelled);
        return;
      }
      final result = await _install(candidate, asset);
      switch (result) {
        case UpdateInstallResult.installed:
          await _finish(UpdateTransferNotice.installed);
        case UpdateInstallResult.permissionRequired:
          await _keepCandidate(UpdateTransferNotice.permissionRequired);
        case UpdateInstallResult.cancelled:
          await _keepCandidate(UpdateTransferNotice.installCancelled);
        case UpdateInstallResult.deferred:
          await _keepCandidate();
      }
    } on UpdateIntegrityException {
      await _finish(UpdateTransferNotice.failed);
    } catch (_) {
      await _keepCandidate(UpdateTransferNotice.installFailed);
    }
  }

  Future<void> openPackage() async {
    final candidate = _candidate;
    final asset = _asset;
    if (_stage != UpdateTransferStage.ready ||
        candidate == null ||
        asset == null ||
        supportsInstall(asset)) {
      return;
    }
    _update(UpdateTransferStage.opening);
    try {
      await verifiedAssetBytes(
        readUpdateCandidate(candidate, () => !_disposed),
        asset,
      ).drain<void>();
      if (_disposed) {
        await _finish(UpdateTransferNotice.cancelled);
        return;
      }
      if (await _openPackage(candidate)) {
        // The system can still be extracting the archive after the client exits.
        _directory = null;
        await _finish(UpdateTransferNotice.opened);
      } else {
        await _keepCandidate(UpdateTransferNotice.openFailed);
      }
    } on UpdateIntegrityException {
      await _finish(UpdateTransferNotice.failed);
    } catch (_) {
      await _keepCandidate(UpdateTransferNotice.openFailed);
    }
  }

  Future<void> _keepCandidate([UpdateTransferNotice? notice]) async {
    if (_disposed) {
      await _finish(notice ?? UpdateTransferNotice.cancelled);
    } else {
      _update(UpdateTransferStage.ready, notice);
    }
  }

  Future<void> _finish(UpdateTransferNotice notice) async {
    final directory = _directory;
    _directory = null;
    _candidate = null;
    try {
      await directory?.delete(recursive: true);
    } on PathNotFoundException {
      // The cache may have been evicted while the package was ready.
    } catch (_) {
      notice = UpdateTransferNotice.cleanupFailed;
    }
    _asset = null;
    _received = 0;
    _update(UpdateTransferStage.idle, notice);
  }

  @override
  void dispose() {
    _disposed = true;
    _stopRate();
    _download?.cancel();
    if (_stage == UpdateTransferStage.ready) {
      unawaited(_finish(UpdateTransferNotice.cancelled));
    }
    super.dispose();
  }
}
