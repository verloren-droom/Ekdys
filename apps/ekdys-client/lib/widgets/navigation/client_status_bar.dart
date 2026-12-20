import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../client_menu_item.dart';
import '../../bridge/plugin_view.dart';
import '../../layout_order.dart';
import '../../navigation/navigation_badge.dart';
import '../../strings.dart';
import '../../theme/theme.dart';
import '../ordered_control.dart';

enum _StatusMenuAction { moveFirst, moveLast, collapse }

/// Presents the host connection indicators and the focused plugin's controls.
class ClientStatusBar extends StatefulWidget {
  const ClientStatusBar({
    super.key,
    required this.strings,
    required this.busy,
    this.view,
    this.showConnection = false,
    this.connected = false,
    this.traffic,
    this.connectionOrigin,
    this.screenPrivacy = false,
    this.onConnectionSettings,
    this.onAction,
    this.pluginOrder = const [],
    this.onPluginOrderChanged,
  });

  final ClientStrings strings;
  final bool busy;
  final PluginView? view;
  final bool showConnection;
  final bool connected;
  final PluginTraffic? traffic;
  final String? connectionOrigin;
  final bool screenPrivacy;
  final VoidCallback? onConnectionSettings;
  final ValueChanged<PluginAction>? onAction;
  final List<String> pluginOrder;
  final ValueChanged<List<String>>? onPluginOrderChanged;

  @override
  State<ClientStatusBar> createState() => _ClientStatusBarState();
}

class _ClientStatusBarState extends State<ClientStatusBar> {
  bool _collapsed = false;
  Timer? _rateExpiry;
  bool _recentRate = false;
  late final AppLifecycleListener _lifecycle;

  bool get _visible => switch (WidgetsBinding.instance.lifecycleState) {
    null || AppLifecycleState.resumed || AppLifecycleState.inactive => true,
    _ => false,
  };

  @override
  void initState() {
    super.initState();
    _lifecycle = AppLifecycleListener(
      onHide: () {
        _rateExpiry?.cancel();
        if (_recentRate) setState(() => _recentRate = false);
      },
    );
    _showRecentRate();
  }

  @override
  void didUpdateWidget(ClientStatusBar oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.showConnection != oldWidget.showConnection ||
        widget.connected != oldWidget.connected ||
        !identical(widget.traffic, oldWidget.traffic)) {
      _showRecentRate();
    }
  }

  void _showRecentRate() {
    _rateExpiry?.cancel();
    _recentRate =
        _visible &&
        widget.showConnection &&
        widget.connected &&
        widget.traffic != null;
    _rateExpiry = _recentRate
        ? Timer(
            const Duration(seconds: 3),
            () => setState(() => _recentRate = false),
          )
        : null;
  }

  @override
  void dispose() {
    _rateExpiry?.cancel();
    _lifecycle.dispose();
    super.dispose();
  }

  String _rate(int? bytes) {
    final sample = widget.traffic;
    if (!widget.connected || bytes == null || sample == null) return '—';
    if (!_recentRate) return '0 B/s';
    final rate = bytes * 1000000 / sample.elapsedMicros;
    if (rate < 1024) return '${rate.round()} B/s';
    if (rate < 1024 * 1024) return '${(rate / 1024).toStringAsFixed(1)} KiB/s';
    return '${(rate / (1024 * 1024)).toStringAsFixed(1)} MiB/s';
  }

  Widget _pluginControl(
    BuildContext context,
    PluginView view,
    PluginStatusItem item,
    List<PluginStatusItem> ordered,
    Map<String, String>? labels,
  ) {
    final key = ValueKey('plugin-status-${item.id}');
    final action = item.action;
    final label = labels?['status.${item.id}'] ?? item.label;
    final icon = switch (item.icon) {
      PluginStatusIcon.people => Icons.people_outline_rounded,
      PluginStatusIcon.inbox => Icons.inbox_outlined,
      PluginStatusIcon.sync => Icons.sync_rounded,
      PluginStatusIcon.upload => Icons.upload_outlined,
      PluginStatusIcon.download => Icons.download_outlined,
      null => null,
    };
    final count = item.count;
    final tooltip = count == null ? label : '$label ($count)';
    final graphic = icon == null
        ? null
        : count == null
        ? Icon(icon, size: 16)
        : Row(
            mainAxisSize: MainAxisSize.min,
            spacing: 4,
            children: [
              Icon(icon, size: 16),
              ExcludeSemantics(
                child: Text(NavigationBadge(count: count).countLabel() ?? ''),
              ),
            ],
          );
    final canMove = ordered.length > 1 && widget.onPluginOrderChanged != null;
    void move(String source, String target) {
      if (_collapsed || !identical(widget.view, view)) return;
      final next = moveItem(
        widget.pluginOrder,
        [for (final entry in view.statusItems) entry.id],
        source,
        target,
      );
      if (next != null) widget.onPluginOrderChanged?.call(next);
    }

    Future<void> showStatusMenu(Offset position) async {
      if (_collapsed || !identical(widget.view, view)) return;
      final selection = await showOrderedControlMenu<_StatusMenuAction>(
        context,
        position,
        [
          if (canMove) ...[
            clientMenuItem(
              context,
              _StatusMenuAction.moveFirst,
              Icons.first_page,
              widget.strings.statusMoveFirst,
              key: 'status-move-first',
              enabled: item.id != ordered.first.id,
            ),
            clientMenuItem(
              context,
              _StatusMenuAction.moveLast,
              Icons.last_page,
              widget.strings.statusMoveLast,
              key: 'status-move-last',
              enabled: item.id != ordered.last.id,
            ),
          ],
          clientMenuItem(
            context,
            _StatusMenuAction.collapse,
            Icons.chevron_left,
            widget.strings.collapsePluginStatus,
            key: 'status-collapse',
          ),
        ],
      );
      if (!mounted || _collapsed || !identical(widget.view, view)) return;
      switch (selection) {
        case _StatusMenuAction.moveFirst:
          move(item.id, ordered.first.id);
        case _StatusMenuAction.moveLast:
          move(item.id, ordered.last.id);
        case _StatusMenuAction.collapse:
          setState(() => _collapsed = true);
        case null:
          return;
      }
    }

    final VoidCallback? dispatch =
        action == null || widget.busy || widget.onAction == null
        ? null
        : () {
            if (identical(widget.view, view)) {
              widget.onAction?.call(
                view.actions.firstWhere((entry) => entry.id == action),
              );
            }
          };
    final text = Text(label, maxLines: 1, overflow: TextOverflow.ellipsis);
    final Widget control;
    if (action == null) {
      control = Padding(
        key: key,
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
        child: graphic == null
            ? text
            : Tooltip(message: tooltip, child: graphic),
      );
    } else if (graphic != null) {
      control = IconButton(
        key: key,
        tooltip: tooltip,
        icon: graphic,
        padding: const EdgeInsets.symmetric(horizontal: 4),
        visualDensity: VisualDensity.compact,
        constraints: const BoxConstraints(minWidth: 32, minHeight: 24),
        onPressed: dispatch,
      );
    } else {
      control = TextButton(
        key: key,
        style: TextButton.styleFrom(
          minimumSize: const Size(36, 24),
          padding: const EdgeInsets.symmetric(horizontal: 8),
          textStyle: Theme.of(context).textTheme.labelSmall,
        ),
        onPressed: dispatch,
        child: text,
      );
    }
    return OrderedControl(
      key: ValueKey(item.id),
      scope: view,
      id: item.id,
      axis: Axis.horizontal,
      onMove: canMove ? move : null,
      onDropOnSelf: showStatusMenu,
      child: control,
    );
  }

  @override
  Widget build(BuildContext context) {
    final strings = widget.strings;
    final view = widget.view;
    final items = view == null
        ? const <PluginStatusItem>[]
        : orderedItems(
            [
              for (final item in view.statusItems)
                if (item.visible) item,
            ],
            widget.pluginOrder,
            (item) => item.id,
          );
    final labels = view?.localized(strings.localeTag)?.labels;
    final colors = Theme.of(context).colorScheme;
    final style = ClientAppearance.of(context).controls['statusBar'];
    return DecoratedBox(
      key: const ValueKey('client-status-bar'),
      position: DecorationPosition.foreground,
      decoration: BoxDecoration(
        border: Border(
          top: BorderSide(
            color: style.color('border') ?? colors.outlineVariant,
            width: style.number('borderWidth') ?? 1,
          ),
        ),
      ),
      child: Material(
        color: style.color('background') ?? colors.surfaceContainerLow,
        child: SafeArea(
          top: false,
          child: ConstrainedBox(
            constraints: const BoxConstraints(minHeight: 28),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 4),
              child: DefaultTextStyle(
                style: Theme.of(context).textTheme.labelSmall!.copyWith(
                  color:
                      contrastForeground(
                        style.color('foreground'),
                        style.color('background'),
                      ) ??
                      colors.onSurfaceVariant,
                  fontSize: style.number('fontSize'),
                ),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                child: LayoutBuilder(
                  builder: (context, bounds) => Row(
                    children: [
                      if (items.isNotEmpty) ...[
                        IconButton(
                          key: const ValueKey('toggle-plugin-status'),
                          tooltip: _collapsed
                              ? strings.expandPluginStatus
                              : strings.collapsePluginStatus,
                          onPressed: () =>
                              setState(() => _collapsed = !_collapsed),
                          icon: Icon(
                            _collapsed
                                ? Icons.chevron_right
                                : Icons.chevron_left,
                            size: 16,
                          ),
                          visualDensity: VisualDensity.compact,
                          constraints: const BoxConstraints(
                            minWidth: 28,
                            minHeight: 24,
                          ),
                          padding: EdgeInsets.zero,
                        ),
                        if (!_collapsed)
                          ConstrainedBox(
                            constraints: BoxConstraints(
                              maxWidth: widget.showConnection
                                  ? bounds.maxWidth * 0.4
                                  : (bounds.maxWidth - 28).clamp(
                                      0.0,
                                      bounds.maxWidth,
                                    ),
                            ),
                            child: SingleChildScrollView(
                              scrollDirection: Axis.horizontal,
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  for (final item in items)
                                    _pluginControl(
                                      context,
                                      view!,
                                      item,
                                      items,
                                      labels,
                                    ),
                                ],
                              ),
                            ),
                          ),
                      ],
                      if (widget.showConnection)
                        Expanded(
                          child: Align(
                            alignment: AlignmentDirectional.centerEnd,
                            heightFactor: 1,
                            child: FittedBox(
                              fit: BoxFit.scaleDown,
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                spacing: 10,
                                children: [
                                  if (widget.screenPrivacy)
                                    Tooltip(
                                      key: const ValueKey(
                                        'status-screen-privacy',
                                      ),
                                      message: strings.screenPrivacyActive,
                                      child: const Icon(
                                        Icons.shield_outlined,
                                        size: 16,
                                      ),
                                    ),
                                  if (widget.onConnectionSettings
                                      case final open?)
                                    IconButton(
                                      key: const ValueKey('status-server'),
                                      tooltip:
                                          widget.connectionOrigin ??
                                          strings.pluginConnectionSettings,
                                      onPressed: open,
                                      padding: EdgeInsets.zero,
                                      visualDensity: VisualDensity.compact,
                                      constraints: const BoxConstraints(
                                        minWidth: 28,
                                        minHeight: 24,
                                      ),
                                      icon: Icon(
                                        widget.connected
                                            ? Icons.cloud_done_outlined
                                            : Icons.cloud_off_outlined,
                                        size: 18,
                                      ),
                                    )
                                  else
                                    Tooltip(
                                      key: const ValueKey('status-server'),
                                      message: widget.connected
                                          ? widget.connectionOrigin ??
                                                strings.server
                                          : strings.pluginConnectionInactive,
                                      child: Icon(
                                        widget.connected
                                            ? Icons.cloud_done_outlined
                                            : Icons.cloud_off_outlined,
                                        size: 18,
                                      ),
                                    ),
                                  Row(
                                    key: const ValueKey('status-bandwidth'),
                                    mainAxisSize: MainAxisSize.min,
                                    spacing: 10,
                                    children: [
                                      Tooltip(
                                        message: strings.statusUploadRate,
                                        child: Text(
                                          '↑ ${_rate(widget.traffic?.uploaded)}',
                                        ),
                                      ),
                                      Tooltip(
                                        message: strings.statusDownloadRate,
                                        child: Text(
                                          '↓ ${_rate(widget.traffic?.downloaded)}',
                                        ),
                                      ),
                                    ],
                                  ),
                                ],
                              ),
                            ),
                          ),
                        )
                      else
                        const Spacer(),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
