import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../build_info.dart';
import '../../display_text.dart';
import '../../navigation/navigation_badge.dart';
import '../../strings.dart';
import '../../updates/client_updates.dart';
import '../../updates/update_transfer.dart';
import '../brand_logo.dart';
import '../client_notice.dart';
import '../navigation/navigation_badge.dart';
import 'settings_action_button.dart';
import 'settings_row.dart';
import 'update_download_dialog.dart';
import 'update_transfer_control.dart';

/// Client updates and the installed versions of the client and bundled CLI.
class VersionPanel extends StatefulWidget {
  const VersionPanel({
    super.key,
    required this.strings,
    required this.info,
    required this.updates,
  });
  final ClientStrings strings;
  final Future<ClientBuildInfo> info;
  final ClientUpdates updates;

  @override
  State<VersionPanel> createState() => _VersionPanelState();
}

class _VersionPanelState extends State<VersionPanel> {
  void _showMessage(String message) {
    ScaffoldMessenger.of(context)
        .showSnackBar(SnackBar(content: Text(message)));
  }

  Future<void> _check(ClientBuildInfo info) async {
    final updates = widget.updates;
    if (updates.busy || updates.transfer.active) return;
    updates.transfer.clearNotice();
    await updates.check(info);
    if (!mounted) return;
    final release = updates.release;
    final status = updates.status;
    final strings = widget.strings;
    final message = strings.updateStatus(status, release?.displayVersion);
    if (message.isEmpty) return;
    final asset = release?.asset;
    if (status == UpdateStatus.available && release != null && asset != null) {
      final transfer = widget.updates.transfer;
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (context) => UpdateDownloadDialog(
          product: 'Ekdys',
          logo: BrandLogo.client,
          installedVersion: displayVersion(_clientVersion(info)),
          availableVersion: displayVersion(release.displayVersion),
          asset: asset,
          notes: release.notes,
          strings: strings,
          downloadLabel: transfer.supportsInstall(asset)
              ? strings.downloadAndInstall
              : strings.prepareUpdate,
        ),
      );
      if (mounted && confirmed == true) {
        final noticeContext = Navigator.of(context).context;
        unawaited(
          transfer.start(
            asset,
            onVerified: () =>
                unawaited(_continueUpdate(transfer, noticeContext, strings)),
          ),
        );
      }
    } else if (status == UpdateStatus.failed) {
      await showClientError(
        context,
        strings,
        message,
        presentation: ErrorPresentation.timedToast,
      );
    } else {
      _showMessage(
        status == UpdateStatus.available
            ? '$message · ${strings.noPlatformAsset}'
            : message,
      );
    }
  }

  Future<void> _continueUpdate(
    ClientUpdateTransfer transfer,
    BuildContext noticeContext,
    ClientStrings strings,
  ) async {
    final asset = transfer.asset;
    if (asset == null || transfer.stage != UpdateTransferStage.ready) return;
    if (asset.requiresManualLaunch) {
      if (noticeContext.mounted) {
        showClientSuccess(noticeContext, strings.updatePackageReady);
      }
      return;
    }
    if (transfer.supportsInstall(asset)) {
      if (noticeContext.mounted) {
        showClientSuccess(noticeContext, strings.updatePackageReady);
      }
      await transfer.install();
    } else {
      await transfer.openPackage();
      if (noticeContext.mounted &&
          (transfer.notice == UpdateTransferNotice.opened ||
              transfer.stage == UpdateTransferStage.ready)) {
        showClientSuccess(
          noticeContext,
          transfer.notice == UpdateTransferNotice.opened
              ? strings.updateArchiveOpened
              : strings.updatePackageReady,
        );
      }
    }
  }

  String _clientVersion(ClientBuildInfo info) => info.preview == null
      ? info.version
      : '${info.version}-preview.${info.preview}';

  Widget _versionRow({
    required String id,
    required String name,
    required String? version,
    required String logo,
    required Widget control,
  }) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 6),
      child: SettingsRow(
        key: ValueKey('$id-row'),
        leading: BrandLogo(logo, size: 20),
        label: MergeSemantics(
          key: ValueKey(id),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(name),
              Text(
                displayVersion(version),
                key: ValueKey('$id-value'),
                style: theme.textTheme.bodySmall?.copyWith(
                  color: theme.colorScheme.onSurfaceVariant,
                  fontFeatures: const [FontFeature.tabularFigures()],
                ),
              ),
            ],
          ),
        ),
        control: control,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final updates = widget.updates;
    return FutureBuilder<ClientBuildInfo>(
      future: widget.info,
      builder: (context, snapshot) => ListenableBuilder(
        listenable: Listenable.merge([updates, updates.transfer]),
        builder: (context, _) {
          final theme = Theme.of(context);
          final info = snapshot.data;
          final checking = updates.status == UpdateStatus.checking;
          final transfer = updates.transfer;
          final notice = transfer.notice;
          final label = checking ? s.checkingUpdates : s.checkUpdates;
          final cli = info?.cli;
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _versionRow(
                id: 'client-version',
                name: s.clientVersion,
                version: info == null ? null : _clientVersion(info),
                logo: BrandLogo.client,
                control: SettingsActionButton(
                  key: const ValueKey('check-updates'),
                  label: label,
                  tooltip: '${s.clientVersion} · $label',
                  onPressed: checking || transfer.active || info == null
                      ? null
                      : () => _check(info),
                  icon: checking
                      ? const SizedBox.square(
                          dimension: 16,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        )
                      : NavigationBadgeIcon(
                          badge: updates.hasUpdate && !transfer.active
                              ? const NavigationBadge(updateAvailable: true)
                              : null,
                          child: const Icon(Icons.refresh_rounded, size: 18),
                        ),
                ),
              ),
              if (transfer.active)
                UpdateTransferControl(transfer: transfer, strings: s)
              else if (notice != null && notice != UpdateTransferNotice.opened)
                Padding(
                  padding: const EdgeInsetsDirectional.only(
                    start: 32,
                    bottom: 4,
                  ),
                  child: Semantics(
                    liveRegion: true,
                    child: Text(
                      updateTransferMessage(s, notice),
                      style: theme.textTheme.bodySmall,
                    ),
                  ),
                ),
              if (cli != null)
                _versionRow(
                  id: 'cli-version',
                  name: s.cliVersion,
                  version: cli.version,
                  logo: BrandLogo.cli,
                  control: Text(
                    s.bundledCli,
                    textAlign: TextAlign.end,
                    style: theme.textTheme.bodySmall?.copyWith(
                      color: theme.colorScheme.onSurfaceVariant,
                    ),
                  ),
                ),
            ],
          );
        },
      ),
    );
  }
}
