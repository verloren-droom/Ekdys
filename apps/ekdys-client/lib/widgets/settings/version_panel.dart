import '../brand_logo.dart';
import '../../navigation/navigation_badge.dart';
import '../navigation/navigation_badge.dart';
import '../client_notice.dart';

import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import '../../build_info.dart';
import '../../display_text.dart';
import 'settings_action_button.dart';
import 'settings_row.dart';
import '../../updates/client_updates.dart';
import '../../updates/release_download.dart';
import '../../strings.dart';
import '../../updates/update_files.dart';

/// Versions, public availability and explicit downloads; no executable install.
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
  ReleaseDownload? _download;
  ReleaseAsset? _activeAsset;
  int _received = 0;

  @override
  void dispose() {
    _download?.cancel();
    super.dispose();
  }

  void _showMessage(String message) {
    ScaffoldMessenger.of(context)
        .showSnackBar(SnackBar(content: Text(message)));
  }

  Future<void> _check(ClientBuildInfo info) async {
    final updates = widget.updates;
    await updates.check(info);
    if (!mounted) return;
    final release = updates.release;
    final s = widget.strings;
    final status = s.updateStatus(updates.status, release?.displayVersion);
    if (status.isEmpty) return;
    final asset = release?.asset;
    if (updates.status == UpdateStatus.available && asset != null) {
      await _offerDownload(status, asset, release?.notes);
      return;
    }
    if (updates.status == UpdateStatus.failed) {
      await showClientError(
        context,
        s,
        status,
        presentation: ErrorPresentation.timedToast,
      );
      return;
    }
    _showMessage(
      updates.status == UpdateStatus.available && release?.asset == null
          ? '$status · ${s.noPlatformAsset}'
          : status,
    );
  }

  Future<void> _checkCli(CliBuildInfo build, int? preview) async {
    final updates = widget.updates;
    await updates.checkCli(build, preview: preview);
    if (!mounted) return;
    final message = widget.strings.cliUpdateStatus(
      updates.cliStatus,
      updates.cliRelease,
    );
    if (message.isEmpty) return;
    final asset = updates.cliRelease?.asset;
    if (updates.cliStatus == UpdateStatus.available && asset != null) {
      await _offerDownload(message, asset, updates.cliRelease?.notes);
      return;
    }
    if (updates.cliStatus == UpdateStatus.failed) {
      await showClientError(
        context,
        widget.strings,
        message,
        presentation: ErrorPresentation.timedToast,
      );
    } else {
      _showMessage(
        updates.cliStatus == UpdateStatus.available &&
                updates.cliRelease?.asset == null
            ? '$message · ${widget.strings.noPlatformAsset}'
            : message,
      );
    }
  }

  Future<void> _offerDownload(
    String title,
    ReleaseAsset asset,
    String? notes,
  ) async {
    final s = widget.strings;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) {
        final theme = Theme.of(context);
        final colors = theme.colorScheme;
        return AlertDialog(
          constraints: const BoxConstraints(maxWidth: 448),
          insetPadding: const EdgeInsets.symmetric(
            horizontal: 20,
            vertical: 24,
          ),
          titleTextStyle: theme.textTheme.titleLarge?.copyWith(
            color: colors.onSurface,
          ),
          scrollable: true,
          title: Text(title),
          content: SizedBox(
            width: double.maxFinite,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (notes != null) ...[Text(notes), const SizedBox(height: 16)],
                DecoratedBox(
                  decoration: BoxDecoration(
                    color: colors.surfaceContainerLow,
                    borderRadius: BorderRadius.circular(12),
                    border: Border.all(color: colors.outlineVariant),
                  ),
                  child: Padding(
                    padding: const EdgeInsets.all(12),
                    child: Row(
                      children: [
                        Icon(
                          Icons.insert_drive_file_outlined,
                          size: 20,
                          color: colors.onSurfaceVariant,
                        ),
                        const SizedBox(width: 12),
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                asset.name,
                                style: theme.textTheme.bodyMedium,
                              ),
                              const SizedBox(height: 2),
                              Text(
                                '${(asset.bytes / 1048576).toStringAsFixed(1)} MiB',
                                style: theme.textTheme.bodySmall?.copyWith(
                                  color: colors.onSurfaceVariant,
                                ),
                              ),
                            ],
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: Text(s.cancel),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: Text(s.downloadUpdate),
            ),
          ],
        );
      },
    );
    if (mounted && confirmed == true) await _downloadUpdate(asset);
  }

  Future<void> _downloadUpdate(ReleaseAsset asset) async {
    if (_download != null) return;
    final download = ReleaseDownload();
    setState(() {
      _download = download;
      _received = 0;
      _activeAsset = asset;
    });
    Directory? temporary;
    String? message;
    try {
      temporary = await (await getTemporaryDirectory()).createTemp(
        'ekdys-update-',
      );
      final candidate = File('${temporary.path}/${asset.name}');
      final progressClock = Stopwatch()..start();
      await download.download(asset, candidate, (bytes) {
        if (mounted &&
            (_received == 0 ||
                bytes == asset.bytes ||
                progressClock.elapsedMilliseconds >= 100)) {
          progressClock.reset();
          setState(() => _received = bytes);
        }
      });
      if (!mounted) return;
      final saved = await saveUpdateFile(candidate);
      message = saved == null
          ? widget.strings.downloadCancelled
          : widget.strings.downloadSaved;
    } catch (_) {
      message = download.cancelled
          ? widget.strings.downloadCancelled
          : widget.strings.downloadFailed;
    } finally {
      try {
        if (temporary != null && await temporary.exists()) {
          await temporary.delete(recursive: true);
        }
      } catch (_) {
        message = widget.strings.downloadCleanupFailed;
      }
      if (mounted) {
        setState(() {
          _download = null;
          _activeAsset = null;
        });
        final s = widget.strings;
        if (message == s.downloadFailed || message == s.downloadCleanupFailed) {
          await showClientError(
            context,
            s,
            message!,
            presentation: ErrorPresentation.dismissibleToast,
          );
        } else if (message != null) {
          _showMessage(message);
        }
      }
    }
  }

  Widget _versionRow({
    required String id,
    required String name,
    required String? version,
    required Widget leading,
    required String actionId,
    required bool checking,
    required bool updateAvailable,
    required VoidCallback? onCheck,
  }) {
    final theme = Theme.of(context);
    final label = checking
        ? widget.strings.checkingUpdates
        : widget.strings.checkUpdates;
    final indicator = checking
        ? const SizedBox.square(
            dimension: 16,
            child: CircularProgressIndicator(strokeWidth: 2),
          )
        : const Icon(Icons.refresh_rounded, size: 18);
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 6),
      child: SettingsRow(
        leading: leading,
        label: MergeSemantics(
          key: ValueKey(id),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(name, style: theme.textTheme.titleSmall),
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
        control: SettingsActionButton(
          key: ValueKey(actionId),
          label: label,
          tooltip: '$name · $label',
          onPressed: onCheck,
          icon: NavigationBadgeIcon(
            badge: updateAvailable
                ? const NavigationBadge(updateAvailable: true)
                : null,
            child: indicator,
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    return FutureBuilder<ClientBuildInfo>(
      future: widget.info,
      builder: (context, snapshot) => ListenableBuilder(
        listenable: widget.updates,
        builder: (context, _) {
          final info = snapshot.data;
          final updates = widget.updates;
          final checking = updates.status == UpdateStatus.checking;
          final busy = _download != null || updates.busy;
          final cli = info?.cli;
          final downloadAsset = updates.downloadAsset;
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _versionRow(
                id: 'client-version',
                name: s.clientVersion,
                version: info == null || info.preview == null
                    ? info?.version
                    : '${info.version}-preview.${info.preview}',
                leading: const BrandLogo(BrandLogo.client, size: 20),
                actionId: 'check-updates',
                checking: checking,
                updateAvailable: updates.release != null,
                onCheck: busy || info == null ? null : () => _check(info),
              ),
              if (cli != null)
                _versionRow(
                  id: 'cli-version',
                  name: s.cliVersion,
                  version: cli.version,
                  leading: const BrandLogo(BrandLogo.cli, size: 20),
                  actionId: 'check-cli-updates',
                  checking: updates.cliStatus == UpdateStatus.checking,
                  updateAvailable: updates.cliUpdateAvailable,
                  onCheck: busy ? null : () => _checkCli(cli, info?.preview),
                ),
              if (downloadAsset != null && _download == null)
                Align(
                  alignment: AlignmentDirectional.centerEnd,
                  child: FilledButton(
                    key: const ValueKey('download-update'),
                    onPressed: busy
                        ? null
                        : () => _downloadUpdate(downloadAsset),
                    child: Text(
                      updates.updateAsset == null
                          ? s.downloadCurrentVersion
                          : s.downloadUpdate,
                    ),
                  ),
                ),
              if (_activeAsset case final asset?) ...[
                const SizedBox(height: 12),
                _downloadProgress(context, s, asset),
              ],
            ],
          );
        },
      ),
    );
  }

  Widget _downloadProgress(
    BuildContext context,
    ClientStrings s,
    ReleaseAsset asset,
  ) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final fraction = _received / asset.bytes;
    final percent = '${_received * 100 ~/ asset.bytes}%';
    return DecoratedBox(
      decoration: BoxDecoration(
        color: colors.surfaceContainerLow,
        border: Border.all(color: colors.outlineVariant),
        borderRadius: BorderRadius.circular(14),
      ),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(16, 14, 16, 8),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Expanded(
                  child: Text(
                    s.downloadingUpdate,
                    style: theme.textTheme.titleSmall,
                  ),
                ),
                const SizedBox(width: 8),
                Text(
                  percent,
                  style: theme.textTheme.titleSmall?.copyWith(
                    color: colors.primary,
                  ),
                ),
              ],
            ),
            const SizedBox(height: 4),
            Text(
              asset.name,
              style: theme.textTheme.bodySmall?.copyWith(
                color: colors.onSurfaceVariant,
              ),
            ),
            const SizedBox(height: 12),
            LinearProgressIndicator(
              value: fraction,
              minHeight: 6,
              borderRadius: BorderRadius.circular(3),
              semanticsLabel: s.downloadingUpdate,
              semanticsValue: percent,
            ),
            Wrap(
              alignment: WrapAlignment.spaceBetween,
              crossAxisAlignment: WrapCrossAlignment.center,
              spacing: 8,
              children: [
                Text(
                  '${(_received / 1048576).toStringAsFixed(1)} / '
                  '${(asset.bytes / 1048576).toStringAsFixed(1)} MiB',
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: colors.onSurfaceVariant,
                  ),
                ),
                TextButton(
                  onPressed: () => _download?.cancel(),
                  child: Text(s.cancel),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
