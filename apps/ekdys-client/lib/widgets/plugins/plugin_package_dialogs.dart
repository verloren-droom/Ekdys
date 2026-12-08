import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_metadata.dart';
import '../../bridge/plugin_progress.dart';
import '../../strings.dart';
import '../client_notice.dart';
import 'plugin_progress_indicator.dart';

Future<T?> showPluginUpdateDialog<T extends Object>(
  BuildContext context, {
  required ClientStrings strings,
  required String plugin,
  required Future<PluginUpdateCheck?> check,
  required String Function(Object?) failure,
  ValueListenable<PluginProgress?>? progress,
  String? actionLabel,
  T? Function(PluginUpdate?)? accept,
  String? unavailable,
  String? summary,
  String? Function(PluginUpdate)? candidateHelp,
  Key? confirmKey,
  String? dismissLabel,
}) => showDialog<T>(
  context: context,
  builder: (context) => FutureBuilder<PluginUpdateCheck?>(
    future: check,
    builder: (context, snapshot) {
      final candidate = snapshot.data?.candidate;
      final waiting = snapshot.connectionState != ConnectionState.done;
      final selection = accept?.call(candidate);
      final help = candidate == null ? null : candidateHelp?.call(candidate);
      return AlertDialog(
        title: PluginDialogTitle(
          title: strings.checkUpdates,
          icon: Icons.update_outlined,
          subtitle: Text(plugin),
        ),
        scrollable: true,
        content: SizedBox(
          width: 410,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 8,
            children: [
              if (summary != null) Text(summary),
              if (waiting)
                PluginProgressIndicator(
                  progress: progress,
                  initial: PluginStage.checking,
                  strings: strings,
                )
              else if (snapshot.hasError)
                Text(failure(snapshot.error))
              else if (candidate != null) ...[
                Text(
                  strings.pluginUpdateVersion(
                    candidate.version,
                    candidate.commit.substring(0, 12),
                  ),
                ),
                SelectableText(candidate.repository),
                SelectableText('SHA-256  ${candidate.sha256}'),
                if (help != null) Text(help),
              ] else if (summary == null || snapshot.data != null)
                Text(switch (snapshot.data?.status) {
                  PluginUpdateStatus.current => strings.pluginUpdateCurrent,
                  PluginUpdateStatus.unsupportedRepository =>
                    strings.pluginRepositoryUnsupported,
                  PluginUpdateStatus.unavailable =>
                    unavailable ?? strings.pluginUpdateUnavailable,
                  _ => unavailable ?? failure(null),
                }),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(
              dismissLabel ??
                  (selection == null ? strings.close : strings.cancel),
            ),
          ),
          if (selection != null && actionLabel != null)
            FilledButton(
              key: confirmKey,
              onPressed: () => Navigator.pop(context, selection),
              child: Text(actionLabel),
            ),
        ],
      );
    },
  ),
);

class PluginStorageDialog extends StatefulWidget {
  const PluginStorageDialog({
    super.key,
    required this.strings,
    required this.plugin,
    required this.target,
    required this.read,
    required this.errorMessage,
    this.server = false,
    this.cleanupBlocked,
  });

  final ClientStrings strings;
  final String plugin;
  final String target;
  final Future<PluginStorageUsage> Function(PluginStorageKind?, String?) read;
  final String Function(Object, PluginStorageKind?) errorMessage;
  final bool server;
  final String? cleanupBlocked;

  @override
  State<PluginStorageDialog> createState() => _PluginStorageDialogState();
}

class _PluginStorageDialogState extends State<PluginStorageDialog> {
  PluginStorageUsage? _usage;
  bool _needsReload = false;
  bool _busy = true;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _load();
    });
  }

  Future<void> _load([PluginStorageKind? clear]) async {
    if (!_busy) {
      setState(() {
        _busy = true;
        _needsReload = false;
      });
    }
    try {
      final usage = await widget.read(clear, _usage?.dataRevision);
      if (!mounted) return;
      setState(() {
        _usage = usage;
        _busy = false;
      });
    } on Object catch (error) {
      if (!mounted) return;
      final s = widget.strings;
      setState(() {
        _usage = null;
        _needsReload = true;
        _busy = false;
      });
      await showClientError(
        context,
        s,
        widget.errorMessage(error, clear),
        title: s.pluginStorage,
      );
    }
  }

  Future<void> _deleteData() async {
    final s = widget.strings;
    final confirmed = await showClientNotice(
      context,
      kind: NoticeKind.warning,
      title: s.pluginClearData,
      message: s.pluginConfirmClearData(widget.target, server: widget.server),
      dismissLabel: s.cancel,
      confirmLabel: s.pluginClearData,
      confirmKey: const ValueKey('confirm-plugin-storage-clear'),
    );
    if (confirmed == true && mounted && !_busy) {
      await _load(PluginStorageKind.data);
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final text = theme.textTheme;
    final usage = _usage;
    final enabled = !_busy && !_needsReload && widget.cleanupBlocked == null;
    String size(int? bytes) =>
        bytes == null ? s.pluginStorageUnknown : s.storageSize(bytes);

    Widget item(
      String label,
      int? bytes, {
      Widget? action,
      String? detail,
      bool total = false,
    }) {
      final row = Padding(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        child: Row(
          children: [
            Expanded(
              child: Text(
                label,
                style: total ? text.titleMedium : text.titleSmall,
              ),
            ),
            Expanded(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  Text(
                    size(bytes),
                    textAlign: TextAlign.end,
                    style: total ? text.titleMedium : null,
                  ),
                  if (detail != null)
                    Text(
                      detail,
                      textAlign: TextAlign.end,
                      style: text.bodySmall?.copyWith(
                        color: theme.colorScheme.onSurfaceVariant,
                      ),
                    ),
                ],
              ),
            ),
            const SizedBox(width: 8),
            SizedBox(width: 104, child: action),
          ],
        ),
      );
      return total
          ? DecoratedBox(
              decoration: BoxDecoration(
                color: theme.colorScheme.surfaceContainerHigh,
                borderRadius: BorderRadius.circular(12),
              ),
              child: row,
            )
          : row;
    }

    return AlertDialog(
      title: PluginDialogTitle(
        title: s.pluginStorage,
        icon: Icons.storage_outlined,
        subtitle: Text(widget.plugin),
      ),
      scrollable: true,
      insetPadding: const EdgeInsets.symmetric(horizontal: 20, vertical: 24),
      contentPadding: const EdgeInsets.fromLTRB(20, 16, 20, 8),
      content: SizedBox(
        width: 390,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (usage != null) ...[
              item(s.pluginStorageTotal, usage.totalBytes, total: true),
              const SizedBox(height: 6),
              item(s.pluginStoragePackage, usage.packageBytes),
              const Divider(height: 1),
              item(
                s.pluginStorageData,
                usage.dataBytes,
                action: Align(
                  alignment: AlignmentDirectional.centerEnd,
                  child: TextButton(
                    key: const ValueKey('clear-plugin-data'),
                    style: TextButton.styleFrom(
                      foregroundColor: theme.colorScheme.error,
                    ),
                    onPressed: enabled && usage.canDeleteData
                        ? _deleteData
                        : null,
                    child: Text(s.pluginClearData),
                  ),
                ),
                detail:
                    widget.server &&
                        (usage.dataBytes ?? 0) > 0 &&
                        !usage.canDeleteData
                    ? s.serverPluginStorageInUse
                    : null,
              ),
              const Divider(height: 1),
              item(
                s.pluginCache,
                usage.cacheBytes,
                action: Align(
                  alignment: AlignmentDirectional.centerEnd,
                  child: TextButton(
                    key: const ValueKey('clear-plugin-cache'),
                    onPressed: enabled && usage.canClearCache
                        ? () => _load(PluginStorageKind.cache)
                        : null,
                    child: Text(s.pluginClearCache),
                  ),
                ),
                detail: widget.server && usage.canClearCache
                    ? s.serverPluginStorageMemory
                    : null,
              ),
              if (widget.cleanupBlocked case final reason?
                  when usage.canDeleteData || usage.canClearCache)
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 12),
                  child: Text(reason, style: text.bodySmall),
                ),
            ],
            if (_busy) const LinearProgressIndicator(),
          ],
        ),
      ),
      actions: [
        if (_needsReload)
          TextButton(
            onPressed: _busy ? null : _load,
            child: Text(s.pluginRefreshStorage),
          ),
        TextButton(
          key: const ValueKey('plugin-details-close'),
          onPressed: () => Navigator.pop(context),
          child: Text(s.close),
        ),
      ],
    );
  }
}

class PluginDialogTitle extends StatelessWidget {
  const PluginDialogTitle({
    super.key,
    required this.title,
    required this.icon,
    this.subtitle,
  });

  final String title;
  final IconData icon;
  final Widget? subtitle;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return Row(
      spacing: 12,
      children: [
        DecoratedBox(
          decoration: BoxDecoration(
            color: colors.secondaryContainer,
            borderRadius: BorderRadius.circular(12),
          ),
          child: Padding(
            padding: const EdgeInsets.all(10),
            child: Icon(icon, size: 22, color: colors.onSecondaryContainer),
          ),
        ),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            spacing: 2,
            children: [
              Text(title),
              if (subtitle case final detail?)
                DefaultTextStyle.merge(
                  style: theme.textTheme.bodyMedium?.copyWith(
                    color: colors.onSurfaceVariant,
                  ),
                  child: detail,
                ),
            ],
          ),
        ),
      ],
    );
  }
}
