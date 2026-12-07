import 'dart:async';
import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:material_ui/material_ui.dart';

import '../client_notice.dart';
import '../../bridge/plugin_progress.dart';
import 'plugin_progress_indicator.dart';
import '../search_input.dart';
import 'plugin_package_dialogs.dart';

import '../client_menu_item.dart';
import '../../bridge/client_bridge.dart';
import '../../bridge/cli_connection.dart';
import '../navigation/navigation_entry.dart';
import '../../bridge/plugin_library.dart';
import '../../bridge/plugin_inspection.dart';
import '../../bridge/plugin_metadata.dart';
import '../../bridge/plugin_view.dart';
import '../../display_text.dart';
import '../../strings.dart';
import '../../theme/theme.dart';
import 'plugin_list_card.dart';
import 'plugin_about_dialog.dart';

enum _PluginAction {
  settings,
  about,
  update,
  permissions,
  storage,
  hideNavigation,
  showNavigation,
  hideBadge,
  showBadge,
  hideStatus,
  showStatus,
  workspace,
  uninstall,
}

/// Host-owned plugin library and management actions.
class PluginManagerPanel extends StatefulWidget {
  const PluginManagerPanel({
    super.key,
    required this.bridge,
    this.ownerFor,
    this.activateOwner,
    this.onEnable,
    this.onOpenInstalled,
    required this.strings,
    required this.onAdd,
    required this.onShowWorkspace,
    this.pluginToEnable,
    required this.badgeHidden,
    this.onBadgeHidden,
    this.statusHidden,
    this.onStatusHidden,
    this.navigationHidden,
    this.onNavigationHidden,
  });
  final ClientBridge bridge;
  final ClientBridge Function(InstalledPlugin)? ownerFor;
  final ClientBridge Function(InstalledPlugin)? activateOwner;
  final Future<void> Function(InstalledPlugin, bool)? onEnable;
  final ValueChanged<InstalledPlugin>? onOpenInstalled;
  final ClientStrings strings;
  final VoidCallback onAdd;
  final VoidCallback onShowWorkspace;
  final (String, String)? pluginToEnable;
  final bool Function(String) badgeHidden;
  final void Function(String, bool)? onBadgeHidden;
  final bool Function(String)? statusHidden;
  final void Function(String, bool)? onStatusHidden;
  final bool Function(String)? navigationHidden;
  final void Function(String, bool)? onNavigationHidden;

  @override
  State<PluginManagerPanel> createState() => _PluginManagerPanelState();
}

class _PluginManagerPanelState extends State<PluginManagerPanel> {
  String _query = '';
  bool _inspecting = false;
  String? _updating;
  final _enableTarget = GlobalKey();
  bool _targetLocated = false;
  bool _highlightExpired = false;
  Timer? _highlightTimer;
  ClientBridge get bridge => widget.bridge;
  ClientStrings get strings => widget.strings;

  @override
  void dispose() {
    _highlightTimer?.cancel();
    super.dispose();
  }

  void _locateEnableTarget() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final target = _enableTarget.currentContext;
      if (!mounted || _targetLocated || target == null) return;
      unawaited(Scrollable.ensureVisible(target, alignment: 0.3));
      setState(() => _targetLocated = true);
      _highlightTimer = Timer(const Duration(seconds: 4), () {
        if (mounted) setState(() => _highlightExpired = true);
      });
    });
  }

  Future<void> _showFailure(String? code, String title) async {
    if (!mounted || code == null) return;
    final s = strings;
    await showClientError(context, s, s.pluginLibraryError(code), title: title);
  }

  Future<void> _inspectLocalPlugin({required bool archive}) async {
    if (_inspecting) return;
    setState(() => _inspecting = true);
    final s = strings;
    try {
      final path = archive
          ? (await openFile(
              acceptedTypeGroups: const [
                XTypeGroup(label: 'TAR.GZ', extensions: ['gz', 'tgz']),
              ],
            ))?.path
          : await getDirectoryPath();
      if (path == null || !mounted) return;
      final report = await inspectWindowsPlugin(path, archive: archive);
      if (!mounted) return;
      await showDialog<void>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(s.inspectLocalPlugin),
          scrollable: true,
          content: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              SelectableText(report.id),
              const SizedBox(height: 4),
              Text('${s.pluginVersion} ${report.version}'),
              const SizedBox(height: 16),
              Text(s.pluginContentSha256),
              SelectableText(report.sha256),
              if (report.archiveSha256 case final digest?) ...[
                const SizedBox(height: 12),
                Text(s.pluginArchiveSha256),
                SelectableText(digest),
              ],
            ],
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: Text(s.close),
            ),
          ],
        ),
      );
    } on Exception {
      if (mounted) {
        await showClientError(
          context,
          s,
          s.pluginInspectionFailed,
          title: s.inspectLocalPlugin,
        );
      }
    } finally {
      if (mounted) setState(() => _inspecting = false);
    }
  }

  Future<void> _enable(InstalledPlugin plugin, {bool review = false}) async {
    if (widget.onEnable case final enable?) return enable(plugin, review);
    final bridge = widget.activateOwner?.call(plugin) ?? this.bridge;
    if (!bridge.canManage(plugin)) return;
    await bridge.enable(plugin, review: review);
    if (bridge.status == BridgeStatus.failed) {
      await _showFailure(bridge.error, strings.permission);
    }
  }

  Widget _pluginSwitch(
    String id, {
    required bool active,
    required bool busy,
    InstalledPlugin? plugin,
  }) => PluginSwitch(
    switchKey: ValueKey('plugin-switch-$id'),
    active: active,
    strings: strings,
    onChanged: busy
        ? null
        : (enabled) async {
            final bridge = plugin == null
                ? this.bridge
                : widget.ownerFor?.call(plugin) ?? this.bridge;
            if (bridge.busy || bridge.library.busy) return;
            if (enabled && plugin != null) {
              await _enable(plugin);
            } else if (!enabled && bridge.plugin == id) {
              await bridge.stop();
              if (bridge.status == BridgeStatus.failed) {
                await _showFailure(bridge.error, strings.disablePlugin);
              }
            }
          },
  );

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([bridge, bridge.library]),
    builder: (context, _) => _library(context),
  );

  Future<void> _uninstall(InstalledPlugin plugin) async {
    final s = strings;
    final confirmed = await showClientNotice(
      context,
      kind: NoticeKind.warning,
      title: s.uninstallPlugin,
      message: '${plugin.id}\n\n${s.uninstallPluginConsent}',
      dismissLabel: s.cancel,
      confirmLabel: s.uninstallPlugin,
      confirmKey: const ValueKey('confirm-uninstall-plugin'),
    );
    if (mounted && confirmed == true) {
      final bridge = widget.ownerFor?.call(plugin) ?? this.bridge;
      if (bridge.plugin == plugin.id) await bridge.stop();
      await bridge.library.uninstall(plugin);
      await _showFailure(bridge.library.error, s.uninstallPlugin);
    }
  }

  Future<void> _about(InstalledPlugin plugin, String title) => showPluginAbout(
    context,
    strings: strings,
    id: plugin.id,
    iconLabel: title,
    logo: bridge.library.logo(plugin),
    version: plugin.version,
    details: bridge.library.about(plugin),
    sha256: plugin.sha256,
  );

  Future<void> _checkUpdate(InstalledPlugin plugin) async {
    final s = strings;
    final candidate = await showPluginUpdateDialog<PluginUpdate>(
      context,
      strings: s,
      plugin: plugin.id,
      check: bridge.library.checkUpdate(plugin),
      progress: bridge.library.progress,
      failure: (_) => [
        s.pluginUpdateCheckFailed,
        if (bridge.library.error case final code?)
          '${s.pluginLibraryError(code)} ($code)',
      ].join('\n'),
      actionLabel: s.pluginInstallUpdate,
      accept: (candidate) => candidate,
      candidateHelp: (_) => s.pluginUpdateConsent,
      confirmKey: const ValueKey('confirm-plugin-update'),
    );
    if (!mounted || candidate == null || !bridge.canManage(plugin)) return;
    final owner = widget.activateOwner?.call(plugin) ?? bridge;
    setState(() => _updating = plugin.id);
    bool updated;
    try {
      updated = await owner.updateInstalled(plugin, candidate);
    } finally {
      if (mounted) setState(() => _updating = null);
    }
    if (!mounted) return;
    if (updated) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(s.pluginUpdated)));
    } else {
      await _showFailure(bridge.library.error, s.pluginInstallUpdate);
    }
  }

  void _settings(InstalledPlugin plugin, PluginView? observed) {
    final bridge = widget.ownerFor?.call(plugin) ?? this.bridge;
    if (observed?.settings.isNotEmpty != true ||
        !identical(bridge.view, observed)) {
      return;
    }
    final generation = bridge.widgetGeneration;
    final s = strings;
    showDialog<void>(
      context: context,
      builder: (context) => ListenableBuilder(
        listenable: bridge,
        builder: (context, _) {
          final view =
              bridge.widgetGeneration == generation &&
                  bridge.status == BridgeStatus.active &&
                  bridge.plugin == plugin.id
              ? bridge.view
              : null;
          return AlertDialog(
            title: PluginDialogTitle(title: s.pluginSettings, icon: Icons.tune),
            scrollable: true,
            content: SizedBox(
              width: 420,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Text(
                    plugin.localizedLabel(
                          s.selectedLanguage.locale.languageCode,
                        ) ??
                        plugin.id,
                    style: Theme.of(context).textTheme.titleSmall,
                  ),
                  const SizedBox(height: 8),
                  if (view == null || view.settings.isEmpty)
                    Text(s.pluginSettingsUnavailable),
                  if (view != null)
                    for (final setting in view.settings)
                      SwitchListTile.adaptive(
                        key: ValueKey('plugin-setting-${setting.id}'),
                        contentPadding: EdgeInsets.zero,
                        title: Text(setting.label),
                        value: setting.enabled,
                        onChanged: bridge.busy
                            ? null
                            : (enabled) =>
                                  bridge.changeSetting(view, setting, enabled),
                      ),
                ],
              ),
            ),
            actions: [
              TextButton(
                key: const ValueKey('plugin-settings-close'),
                onPressed: () => Navigator.pop(context),
                child: Text(s.close),
              ),
            ],
          );
        },
      ),
    );
  }

  Widget _pluginRow(
    BuildContext context,
    InstalledPlugin plugin,
    PluginView? activeView,
    bool busy, {
    required bool highlighted,
  }) {
    final s = strings;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final style = ClientAppearance.of(context)
        .controlsFor(theme.brightness)['pluginList'];
    final foreground = style.color('foreground');
    final bridge = widget.ownerFor?.call(plugin) ?? this.bridge;
    final stage = bridge.startupStageFor(plugin);
    final active = activeView != null;
    final title =
        plugin.localizedLabel(s.selectedLanguage.locale.languageCode) ??
        plugin.id;
    final identity = Row(
      children: [
        IconTheme.merge(
          data: IconThemeData(color: foreground ?? colors.primary),
          child: NavigationGraphic(
            id: plugin.id,
            label: title,
            logo: bridge.library.logo(plugin),
            size: 24,
          ),
        ),
        const SizedBox(width: 10),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                title,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: theme.textTheme.titleSmall?.copyWith(
                  color: foreground,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(height: 4),
              Wrap(
                spacing: 8,
                runSpacing: 2,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  if (title != plugin.id)
                    Text(
                      plugin.id,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: theme.textTheme.bodySmall?.copyWith(
                        color: foreground ?? colors.onSurfaceVariant,
                      ),
                    ),
                  Text(
                    displayVersion(plugin.version),
                    style: theme.textTheme.labelMedium?.copyWith(
                      color: foreground ?? colors.onSurfaceVariant,
                    ),
                  ),
                  if (!active && !plugin.canEnable)
                    Text(
                      s.pluginRuntimeUnsupported,
                      style: theme.textTheme.labelMedium?.copyWith(
                        color: foreground ?? colors.onSurfaceVariant,
                      ),
                    ),
                ],
              ),
            ],
          ),
        ),
      ],
    );
    final actions = Wrap(
      alignment: WrapAlignment.end,
      crossAxisAlignment: WrapCrossAlignment.center,
      spacing: 6,
      children: [
        if (active || plugin.canEnable)
          _pluginSwitch(plugin.id, active: active, busy: busy, plugin: plugin),
        PopupMenuButton<_PluginAction>(
          key: ValueKey('plugin-menu-${plugin.id}'),
          enabled: !busy,
          tooltip: s.pluginActions,
          icon: const Icon(Icons.more_horiz),
          position: PopupMenuPosition.under,
          menuPadding: const EdgeInsets.symmetric(vertical: 4),
          onSelected: (action) {
            switch (action) {
              case _PluginAction.settings:
                _settings(plugin, activeView);
              case _PluginAction.about:
                _about(plugin, title);
              case _PluginAction.update:
                _checkUpdate(plugin);
              case _PluginAction.permissions:
                _enable(plugin, review: true);
              case _PluginAction.storage:
                showDialog<void>(
                  context: context,
                  builder: (_) => PluginStorageDialog(
                    strings: s,
                    plugin: title,
                    target: plugin.id,
                    cleanupBlocked:
                        bridge.isActive(plugin) && !bridge.usesAccount
                        ? s.pluginLibraryError('plugin_storage_in_use')
                        : null,
                    read: (clear, _) =>
                        bridge.library.storageUsage(plugin, clear: clear),
                    errorMessage: (error, clear) =>
                        s.pluginLibraryError(switch (error) {
                          CliOperationError(:final code) => code,
                          _ =>
                            clear == null
                                ? 'plugin_storage_unavailable'
                                : 'plugin_storage_clear_unknown',
                        }),
                  ),
                );
              case _PluginAction.hideNavigation:
              case _PluginAction.showNavigation:
                widget.onNavigationHidden?.call(
                  plugin.id,
                  action == _PluginAction.hideNavigation,
                );
              case _PluginAction.hideBadge:
              case _PluginAction.showBadge:
                widget.onBadgeHidden?.call(
                  plugin.id,
                  action == _PluginAction.hideBadge,
                );
              case _PluginAction.hideStatus:
              case _PluginAction.showStatus:
                widget.onStatusHidden?.call(
                  plugin.id,
                  action == _PluginAction.hideStatus,
                );
              case _PluginAction.workspace:
                if (widget.onOpenInstalled case final open?) {
                  open(plugin);
                } else {
                  widget.onShowWorkspace();
                }
              case _PluginAction.uninstall:
                _uninstall(plugin);
            }
          },
          itemBuilder: (_) {
            final navigationHidden =
                widget.navigationHidden?.call(plugin.id) ?? false;
            final statusHidden = widget.statusHidden?.call(plugin.id);
            final badgeHidden = widget.badgeHidden(plugin.id);
            return [
              if (activeView?.settings.isNotEmpty == true)
                clientMenuItem(
                  context,
                  _PluginAction.settings,
                  Icons.tune,
                  s.pluginSettings,
                  key: 'settings-${plugin.id}',
                ),
              if (active || widget.onOpenInstalled != null)
                clientMenuItem(
                  context,
                  _PluginAction.workspace,
                  Icons.open_in_new,
                  s.openWorkspace,
                  key: 'workspace-${plugin.id}',
                ),
              clientMenuItem(
                context,
                _PluginAction.about,
                Icons.info_outline,
                s.pluginAbout,
                key: 'about-${plugin.id}',
              ),
              clientMenuItem(
                context,
                _PluginAction.update,
                Icons.update_outlined,
                s.checkUpdates,
                key: 'check-update-${plugin.id}',
              ),
              if (plugin.canEnable)
                clientMenuItem(
                  context,
                  _PluginAction.permissions,
                  Icons.shield_outlined,
                  s.permission,
                  key: 'details-${plugin.id}',
                ),
              clientMenuItem(
                context,
                _PluginAction.storage,
                Icons.storage_outlined,
                s.pluginStorage,
                key: 'storage-${plugin.id}',
              ),
              if (plugin.navigationLabel != null &&
                  widget.onNavigationHidden != null)
                clientMenuItem(
                  context,
                  navigationHidden
                      ? _PluginAction.showNavigation
                      : _PluginAction.hideNavigation,
                  navigationHidden
                      ? Icons.visibility_outlined
                      : Icons.visibility_off_outlined,
                  navigationHidden
                      ? s.showPluginNavigation
                      : s.hidePluginNavigation,
                  key: 'hide-plugin-navigation-${plugin.id}',
                ),
              if (widget.onBadgeHidden != null)
                clientMenuItem(
                  context,
                  badgeHidden
                      ? _PluginAction.showBadge
                      : _PluginAction.hideBadge,
                  badgeHidden
                      ? Icons.notifications_outlined
                      : Icons.notifications_off_outlined,
                  badgeHidden ? s.showPluginBadge : s.hidePluginBadge,
                  key: 'hide-plugin-badge-${plugin.id}',
                ),
              if (statusHidden != null)
                clientMenuItem(
                  context,
                  statusHidden
                      ? _PluginAction.showStatus
                      : _PluginAction.hideStatus,
                  statusHidden
                      ? Icons.visibility_outlined
                      : Icons.visibility_off_outlined,
                  statusHidden ? s.showPluginStatus : s.hidePluginStatus,
                  enabled: widget.onStatusHidden != null,
                  key: 'hide-plugin-status-${plugin.id}',
                ),
              const PopupMenuDivider(height: 8),
              clientMenuItem(
                context,
                _PluginAction.uninstall,
                Icons.delete_outline,
                s.uninstallPlugin,
                key: 'uninstall-${plugin.id}',
                destructive: true,
              ),
            ];
          },
        ),
      ],
    );
    return PluginListCard(
      cardKey: ValueKey('installed-${plugin.id}'),
      active: active,
      highlighted: highlighted,
      identity: identity,
      footer: stage == null
          ? null
          : PluginProgressIndicator.stage(
              key: ValueKey('plugin-startup-progress-${plugin.id}'),
              initial: stage,
              strings: s,
            ),
      actions: actions,
    );
  }

  Widget _library(BuildContext context) {
    final library = bridge.library;
    final s = strings;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final items = library.items;
    final language = s.selectedLanguage.locale.languageCode;
    final query = _query;
    final matching = query.isEmpty
        ? items
        : items
              .where(
                (plugin) =>
                    plugin.id.contains(query) ||
                    displayVersion(plugin.version).contains(query) ||
                    (plugin
                            .localizedLabel(language)
                            ?.toLowerCase()
                            .contains(query) ??
                        false),
              )
              .toList(growable: false);
    final target = widget.pluginToEnable;
    final targetIndex = target == null
        ? -1
        : matching.indexWhere((plugin) => (plugin.id, plugin.sha256) == target);
    final locatingTarget = targetIndex >= 0 && !_targetLocated;
    final busy = bridge.busy || library.busy;
    final runtimeUnavailable =
        bridge.runtime.status == RuntimeStatus.unavailable;
    final canInspect = runtimeUnavailable && Platform.isWindows;
    final add = FilledButton.icon(
      key: const ValueKey('add-plugin'),
      onPressed: busy ? null : widget.onAdd,
      icon: const Icon(Icons.add, size: 18),
      label: Text(s.addPlugin),
    );
    if (library.catalogReadFailed) {
      return Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(s.pluginListUnavailable),
            TextButton.icon(
              onPressed: busy || !library.available ? null : library.refresh,
              icon: const Icon(Icons.refresh),
              label: Text(s.refreshPluginList),
            ),
          ],
        ),
      );
    }
    final current = bridge.status == BridgeStatus.active ? bridge.view : null;
    if (items.isEmpty && current == null) {
      return Center(
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(
                Icons.widgets_outlined,
                color: colors.onSurfaceVariant,
                size: 38,
              ),
              const SizedBox(height: 16),
              Text(
                canInspect
                    ? s.inspectLocalPlugin
                    : runtimeUnavailable
                    ? s.runtimeStatus(RuntimeStatus.unavailable)
                    : s.emptyTitle,
                style: theme.textTheme.titleLarge,
                textAlign: TextAlign.center,
              ),
              if (!runtimeUnavailable) ...[const SizedBox(height: 20), add],
              if (canInspect) ...[
                const SizedBox(height: 6),
                Text(
                  s.pluginExecutionUnavailable,
                  style: theme.textTheme.bodySmall,
                  textAlign: TextAlign.center,
                ),
                const SizedBox(height: 20),
                Wrap(
                  alignment: WrapAlignment.center,
                  spacing: 10,
                  runSpacing: 8,
                  children: [
                    FilledButton.icon(
                      onPressed: _inspecting
                          ? null
                          : () => _inspectLocalPlugin(archive: true),
                      icon: const Icon(Icons.archive_outlined, size: 18),
                      label: Text(s.localPluginArchive),
                    ),
                    OutlinedButton.icon(
                      onPressed: _inspecting
                          ? null
                          : () => _inspectLocalPlugin(archive: false),
                      icon: const Icon(Icons.folder_open_outlined, size: 18),
                      label: Text(s.localPlugin),
                    ),
                  ],
                ),
              ],
            ],
          ),
        ),
      );
    }
    if (locatingTarget) _locateEnableTarget();
    return Center(
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 840),
        child: ListView.builder(
          key: const ValueKey('installed-plugins'),
          padding: const EdgeInsets.all(20),
          // Lay out the bounded catalog once to locate a variable-height row.
          scrollCacheExtent: locatingTarget
              ? const ScrollCacheExtent.pixels(double.infinity)
              : null,
          itemCount: 1 + matching.length,
          itemBuilder: (context, index) {
            if (index == 0) {
              return Padding(
                padding: const EdgeInsets.only(bottom: 12),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    if (items.isEmpty)
                      add
                    else
                      LayoutBuilder(
                        builder: (context, bounds) {
                          final search = SearchInput(
                            key: const ValueKey('search-plugins'),
                            label: s.searchPlugins,
                            onChanged: (value) {
                              final normalized = value.trim().toLowerCase();
                              if (normalized != _query) {
                                setState(() => _query = normalized);
                              }
                            },
                          );
                          final compact =
                              bounds.maxWidth <
                              340 * MediaQuery.textScalerOf(context).scale(1);
                          return Row(
                            children: [
                              Expanded(child: search),
                              SizedBox(width: compact ? 8 : 12),
                              if (compact)
                                IconButton.filled(
                                  key: const ValueKey('add-plugin'),
                                  onPressed: busy ? null : widget.onAdd,
                                  icon: const Icon(Icons.add),
                                  tooltip: s.addPlugin,
                                )
                              else
                                add,
                            ],
                          );
                        },
                      ),
                    if (matching.isEmpty && items.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(top: 12),
                        child: Text(s.noMatchingPlugins),
                      ),
                    if (current != null &&
                        !items.any((plugin) => plugin.id == bridge.plugin))
                      Wrap(
                        children: [
                          TextButton(
                            onPressed: widget.onShowWorkspace,
                            child: Text(s.openWorkspace),
                          ),
                          _pluginSwitch(
                            bridge.plugin,
                            active: true,
                            busy: busy,
                          ),
                        ],
                      ),
                  ],
                ),
              );
            }
            final itemIndex = index - 1;
            final plugin = matching[itemIndex];
            final owner = widget.ownerFor?.call(plugin) ?? bridge;
            final targetRow = itemIndex == targetIndex;
            final card = _pluginRow(
              context,
              plugin,
              owner.isActive(plugin) ? owner.view : null,
              busy,
              highlighted: targetRow && !_highlightExpired,
            );
            final row = targetRow
                ? KeyedSubtree(key: _enableTarget, child: card)
                : card;
            if (_updating != plugin.id) return row;
            return Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                row,
                PluginProgressIndicator(
                  progress: bridge.library.progress,
                  initial: PluginStage.installing,
                  strings: s,
                ),
              ],
            );
          },
        ),
      ),
    );
  }
}
