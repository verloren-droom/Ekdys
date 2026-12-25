import 'dart:async';

import 'package:flutter/rendering.dart'
    show MatrixUtils, RenderAbstractViewport;
import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import '../../updates/release_asset.dart';
import '../../updates/update_transfer.dart';

String updateTransferMessage(ClientStrings s, UpdateTransferNotice notice) =>
    switch (notice) {
      UpdateTransferNotice.opened => s.updateArchiveOpened,
      UpdateTransferNotice.saved => s.downloadSaved,
      UpdateTransferNotice.installed => s.updateInstalled,
      UpdateTransferNotice.cancelled => s.downloadCancelled,
      UpdateTransferNotice.failed => s.downloadFailed,
      UpdateTransferNotice.cleanupFailed => s.downloadCleanupFailed,
      UpdateTransferNotice.permissionRequired => s.updateInstallPermission,
      UpdateTransferNotice.installCancelled => s.updateInstallCancelled,
      UpdateTransferNotice.installFailed => s.updateInstallFailed,
      UpdateTransferNotice.openFailed => s.updateOpenFailed,
      UpdateTransferNotice.saveFailed => s.updateSaveFailed,
    };

class UpdateTransferControl extends StatefulWidget {
  const UpdateTransferControl({
    super.key,
    required this.transfer,
    required this.strings,
  });

  final ClientUpdateTransfer transfer;
  final ClientStrings strings;

  @override
  State<UpdateTransferControl> createState() => _UpdateTransferControlState();
}

class _UpdateTransferControlState extends State<UpdateTransferControl>
    with WidgetsBindingObserver {
  bool _expanded = false;
  ClientUpdateTransfer get transfer => widget.transfer;
  ClientStrings get strings => widget.strings;
  late final _rateLabel = GlobalKey();
  late final _refreshClock = WidgetsBinding.instance.samplingClock.stopwatch();
  late final _rateClock = WidgetsBinding.instance.samplingClock.stopwatch();
  ScrollPosition? _scroll;
  ClientUpdateTransfer? _observed;
  Timer? _refreshTimer;
  Timer? _rateTimer;
  int? _previousBytes;
  int _speed = 0;
  late int _displayed = transfer.received;
  bool _routeActive = false;
  bool _checkPending = false;

  bool get _canObserve =>
      _routeActive &&
      transfer.stage == UpdateTransferStage.downloading &&
      switch (WidgetsBinding.instance.lifecycleState) {
        null || AppLifecycleState.resumed || AppLifecycleState.inactive => true,
        _ => false,
      };

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _routeActive =
        ModalRoute.isCurrentOf(context) != false &&
        TickerMode.valuesOf(context).enabled;
    final position = Scrollable.maybeOf(context)?.position;
    if (position != _scroll) {
      _scroll?.removeListener(_checkVisibility);
      _scroll = position?..addListener(_checkVisibility);
    }
    _checkVisibility();
  }

  @override
  void didUpdateWidget(UpdateTransferControl oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.transfer != transfer) {
      _stopObserving();
      _expanded = false;
      _displayed = transfer.received;
    }
    _checkVisibility();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) =>
      _checkVisibility();

  @override
  void didChangeMetrics() => _checkVisibility();

  bool _inView(BuildContext? target) {
    final box = target?.findRenderObject();
    if (box is! RenderBox || !box.attached || !box.hasSize) return false;
    final viewport = RenderAbstractViewport.maybeOf(box);
    if (viewport == null) return true;
    final bounds = MatrixUtils.transformRect(
      box.getTransformTo(viewport),
      box.paintBounds,
    );
    return viewport.paintBounds.overlaps(bounds);
  }

  void _checkVisibility() {
    // Hidden applications may never produce another frame.
    if (!_canObserve) {
      _stopObserving();
      return;
    }
    if (_checkPending) return;
    _checkPending = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _checkPending = false;
      if (!mounted || !_canObserve) return;
      if (!_inView(context)) {
        _stopObserving();
        return;
      }
      if (_observed == null) {
        // A pause followed by a resume can occur before the next build.
        _observed = transfer;
        transfer.addListener(_stopObserving);
        transfer.progress.addListener(_onBytes);
        if (_displayed != transfer.received) _refresh();
      }
      if (_expanded && _inView(_rateLabel.currentContext)) {
        if (_previousBytes == null) {
          _previousBytes = transfer.received;
          if (_speed != 0) setState(() => _speed = 0);
        }
      } else {
        _stopRate();
      }
    });
  }

  void _onBytes() {
    if (_refreshTimer == null) {
      final wait = const Duration(milliseconds: 100) - _refreshClock.elapsed;
      if (!_refreshClock.isRunning || wait <= Duration.zero) {
        _refresh();
      } else {
        _refreshTimer = Timer(wait, _refresh);
      }
    }
    if (_previousBytes != null && _rateTimer == null) _scheduleRate();
  }

  void _refresh() {
    _refreshTimer = null;
    if (!_canObserve) return;
    _refreshClock
      ..reset()
      ..start();
    setState(() => _displayed = transfer.received);
  }

  void _scheduleRate() {
    _rateClock
      ..reset()
      ..start();
    _rateTimer = Timer(const Duration(seconds: 1), () {
      _rateTimer = null;
      if (!_canObserve) return;
      final bytes = transfer.received;
      final delta = bytes - _previousBytes!;
      _previousBytes = bytes;
      final elapsed = _rateClock.elapsedMicroseconds;
      final speed = delta * Duration.microsecondsPerSecond ~/ elapsed;
      if (_speed != speed) setState(() => _speed = speed);
      // Show zero once when the stream stalls, then wait for another chunk.
      if (delta > 0) _scheduleRate();
    });
  }

  void _stopRate() {
    _rateTimer?.cancel();
    _rateTimer = null;
    _previousBytes = null;
  }

  void _stopObserving() {
    final observed = _observed;
    if (observed == null) return;
    observed.removeListener(_stopObserving);
    observed.progress.removeListener(_onBytes);
    _observed = null;
    _refreshTimer?.cancel();
    _refreshTimer = null;
    _refreshClock.stop();
    _stopRate();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _scroll?.removeListener(_checkVisibility);
    _stopObserving();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = strings;
    final stage = transfer.stage;
    final status = switch (stage) {
      UpdateTransferStage.downloading => s.downloadingUpdate,
      UpdateTransferStage.paused => s.downloadPaused,
      UpdateTransferStage.verifying => s.verifyingUpdate,
      UpdateTransferStage.cancelling => s.cancellingUpdate,
      UpdateTransferStage.ready => s.updatePackageReady,
      UpdateTransferStage.installing => s.installingUpdate,
      UpdateTransferStage.opening => s.openingUpdatePackage,
      UpdateTransferStage.saving => s.savingUpdate,
      UpdateTransferStage.idle => '',
    };
    return Padding(
      key: const ValueKey('client-update-transfer'),
      padding: const EdgeInsets.only(bottom: 4),
      child: stage == UpdateTransferStage.ready
          ? Align(
              alignment: AlignmentDirectional.centerEnd,
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 320),
                child: _ready(context),
              ),
            )
          : _progress(context, status, stage),
    );
  }

  Widget _progress(
    BuildContext context,
    String status,
    UpdateTransferStage stage,
  ) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final paused = stage == UpdateTransferStage.paused;
    final determinate = stage == UpdateTransferStage.downloading || paused;
    final total = transfer.asset?.bytes ?? 1;
    final received = paused ? transfer.received : _displayed;
    final percent = '${received * 100 ~/ total}%';
    final speed = _previousBytes == null ? 0 : _speed;
    final toggle = _expanded
        ? strings.hideDownloadDetails
        : strings.showDownloadDetails;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Semantics(
          button: true,
          expanded: _expanded,
          label: toggle,
          child: Tooltip(
            message: toggle,
            excludeFromSemantics: true,
            child: InkWell(
              key: const ValueKey('update-progress-toggle'),
              onTap: () {
                setState(() => _expanded = !_expanded);
                _checkVisibility();
              },
              borderRadius: BorderRadius.circular(8),
              child: Padding(
                padding: const EdgeInsets.symmetric(vertical: 13),
                child: LinearProgressIndicator(
                  value: determinate ? received / total : null,
                  color: paused ? colors.onSurfaceVariant : null,
                  backgroundColor: colors.surfaceContainerHighest,
                  minHeight: 6,
                  borderRadius: BorderRadius.circular(3),
                  semanticsLabel: status,
                  semanticsValue: determinate ? percent : null,
                ),
              ),
            ),
          ),
        ),
        if (_expanded)
          Row(
            key: const ValueKey('update-progress-details'),
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  spacing: 3,
                  children: [
                    if (determinate) ...[
                      Text(
                        '$percent · ${formatUpdateBytes(received, total, includeUnit: false)}'
                        ' / ${formatUpdateBytes(total, total)}',
                        style: theme.textTheme.labelMedium?.copyWith(
                          fontFeatures: const [FontFeature.tabularFigures()],
                        ),
                      ),
                      Text(
                        paused
                            ? strings.downloadPausedShort
                            : '${formatUpdateBytes(speed, speed)}/s',
                        key: _rateLabel,
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: colors.onSurfaceVariant,
                        ),
                      ),
                    ] else
                      Text(status, style: theme.textTheme.bodySmall),
                  ],
                ),
              ),
              if (determinate || stage == UpdateTransferStage.verifying)
                _actions(context, determinate, paused),
            ],
          ),
      ],
    );
  }

  Widget _actions(BuildContext context, bool canPause, bool paused) {
    final colors = Theme.of(context).colorScheme;
    final style = IconButton.styleFrom(
      foregroundColor: colors.onSurfaceVariant,
      minimumSize: const Size(44, 48),
      maximumSize: const Size(44, 48),
      padding: EdgeInsets.zero,
      visualDensity: VisualDensity.standard,
      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
    );
    return Row(
      mainAxisSize: MainAxisSize.min,
      spacing: 4,
      children: [
        if (canPause)
          IconButton(
            style: style,
            onPressed: paused ? transfer.resume : transfer.pause,
            tooltip: paused
                ? strings.resumeUpdateDownload
                : strings.pauseUpdateDownload,
            icon: Icon(
              paused ? Icons.play_arrow_rounded : Icons.pause_rounded,
              color: paused ? colors.primary : null,
              size: 18,
            ),
          ),
        IconButton(
          style: style,
          onPressed: transfer.cancel,
          tooltip: strings.cancelUpdateDownload,
          icon: const Icon(Icons.close_rounded, size: 18),
        ),
      ],
    );
  }

  Widget _ready(BuildContext context) {
    final s = strings;
    final asset = transfer.asset;
    final issue = transfer.notice;
    final install = asset != null && transfer.supportsInstall(asset);
    final save =
        asset?.requiresManualLaunch == true ||
        issue == UpdateTransferNotice.openFailed ||
        issue == UpdateTransferNotice.saveFailed;
    final cancel = IconButton(
      onPressed: transfer.cancel,
      tooltip: s.cancelUpdateDownload,
      icon: const Icon(Icons.close_rounded, size: 18),
    );
    final primary = FilledButton.tonal(
      onPressed: install
          ? transfer.install
          : save
          ? transfer.save
          : transfer.openPackage,
      style: FilledButton.styleFrom(
        minimumSize: const Size(0, 40),
        padding: const EdgeInsets.symmetric(horizontal: 12),
      ),
      child: Text(
        install
            ? issue == UpdateTransferNotice.permissionRequired
                  ? s.allowUpdateInstall
                  : s.updateNow
            : save
            ? s.saveUpdate
            : s.prepareUpdate,
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
      ),
    );
    final Widget actions = install && issue != null
        ? Wrap(
            alignment: WrapAlignment.end,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              cancel,
              TextButton(onPressed: transfer.save, child: Text(s.saveUpdate)),
              primary,
            ],
          )
        : Row(
            mainAxisSize: MainAxisSize.min,
            spacing: 4,
            children: [
              cancel,
              Flexible(child: primary),
            ],
          );
    if (issue == null) {
      return Semantics(label: s.updatePackageReady, child: actions);
    }
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.end,
      children: [
        Semantics(
          liveRegion: true,
          child: Text(
            updateTransferMessage(s, issue),
            style: Theme.of(context).textTheme.bodySmall,
            textAlign: TextAlign.end,
          ),
        ),
        actions,
      ],
    );
  }
}
