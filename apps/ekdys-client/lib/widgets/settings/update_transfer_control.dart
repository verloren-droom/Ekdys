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

class _UpdateTransferControlState extends State<UpdateTransferControl> {
  bool _expanded = false;
  ClientUpdateTransfer get transfer => widget.transfer;
  ClientStrings get strings => widget.strings;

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
    final percent = '${transfer.received * 100 ~/ total}%';
    final amount =
        '${formatUpdateBytes(transfer.received, total, includeUnit: false)} / ${formatUpdateBytes(total, total)}';
    final speed = transfer.bytesPerSecond;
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
              onTap: () => setState(() => _expanded = !_expanded),
              borderRadius: BorderRadius.circular(8),
              child: Padding(
                padding: const EdgeInsets.symmetric(vertical: 13),
                child: LinearProgressIndicator(
                  value: determinate ? transfer.received / total : null,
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
                        '$percent · $amount',
                        style: theme.textTheme.labelMedium?.copyWith(
                          fontFeatures: const [FontFeature.tabularFigures()],
                        ),
                      ),
                      Text(
                        paused
                            ? strings.downloadPausedShort
                            : '${formatUpdateBytes(speed, speed)}/s',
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
