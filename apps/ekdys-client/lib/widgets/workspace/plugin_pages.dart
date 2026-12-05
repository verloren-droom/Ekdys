import 'dart:async';

import 'package:flutter/semantics.dart' show CustomSemanticsAction;
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_view.dart';
import '../../display_text.dart';
import '../../navigation/navigation_badge.dart';
import '../client_menu_item.dart';
import '../navigation/navigation_badge.dart';
import '../overflow_label.dart';
import 'plugin_action_icon.dart';
import 'plugin_avatar.dart';

class PluginPages extends StatefulWidget {
  const PluginPages({
    super.key,
    required this.navigation,
    required this.label,
    required this.emptyText,
    required this.busy,
    required this.onSelect,
    required this.searchLabel,
    required this.clearSearchLabel,
    required this.noMatches,
    required this.unreadLabel,
    required this.groupLabel,
    required this.query,
    required this.onSearch,
    required this.toolbarLabel,
    required this.toolbarActivity,
    required this.actions,
    required this.onToolbarAction,
    required this.actionLabels,
    required this.cancelLabel,
    required this.onEntryAction,
    required this.accountAvatar,
    this.emptyPanel,
    this.listActions,
  });

  final PluginWorkspaceNavigation navigation;
  final String label;
  final String emptyText;
  final bool busy;
  final ValueChanged<String> onSelect;
  final String? searchLabel;
  final String clearSearchLabel;
  final String noMatches;
  final String Function(int) unreadLabel;
  final String groupLabel;
  final String query;
  final ValueChanged<String> onSearch;
  final String toolbarLabel;
  final Map<String, int> toolbarActivity;
  final List<PluginAction> actions;
  final ValueChanged<PluginAction> onToolbarAction;
  final Map<String, String> actionLabels;
  final String cancelLabel;
  final Future<bool> Function(String action, String item) onEntryAction;
  final ImageProvider? Function(String?) accountAvatar;
  final Widget? emptyPanel;
  final Widget? listActions;

  @override
  State<PluginPages> createState() => _PluginPagesState();
}

class _PluginPagesState extends State<PluginPages> {
  String? _revealed;
  double _swipeDistance = 0;

  void _reveal(String? id) {
    if (_revealed != id) setState(() => _revealed = id);
  }

  @override
  void didUpdateWidget(PluginPages oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(widget.navigation, oldWidget.navigation) ||
        widget.query != oldWidget.query ||
        widget.busy) {
      _revealed = null;
    }
  }

  String _label(PluginNavigationEntryAction action) =>
      widget.actionLabels['action.${action.id}'] ?? action.label;

  String _actionLabel(PluginAction action) =>
      widget.actionLabels['action.${action.id}'] ?? action.label;

  Future<void> _activate(
    PluginPageEntry item,
    PluginNavigationEntryAction action,
  ) async {
    final navigation = widget.navigation;
    final onAction = widget.onEntryAction;
    _reveal(null);
    if (!action.destructive) {
      await onAction(action.id, item.id);
      return;
    }
    final label = _label(action);
    final cancel = widget.cancelLabel;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) {
        final colors = Theme.of(context).colorScheme;
        return AlertDialog(
          title: Text(label),
          content: Text(item.label),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: Text(cancel),
            ),
            FilledButton(
              key: const ValueKey('plugin-confirm-entry-action'),
              style: FilledButton.styleFrom(
                backgroundColor: colors.error,
                foregroundColor: colors.onError,
              ),
              onPressed: () => Navigator.pop(context, true),
              child: Text(label),
            ),
          ],
        );
      },
    );
    if (confirmed == true &&
        mounted &&
        !widget.busy &&
        identical(widget.navigation, navigation)) {
      await onAction(action.id, item.id);
    }
  }

  List<Widget> _toolbarItems() {
    final byId = {for (final action in widget.actions) action.id: action};
    final dispatch = widget.onToolbarAction;
    return [
      for (final id in widget.navigation.toolbarActions)
        if (byId[id] case final action?)
          MenuItemButton(
            key: ValueKey('plugin-toolbar-$id'),
            leadingIcon: action.icon == null
                ? null
                : Icon(action.icon!.glyph, size: 18),
            onPressed: widget.busy ? null : () => dispatch(action),
            child: Row(
              spacing: 8,
              children: [
                Expanded(
                  child: Text(
                    _actionLabel(action),
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
                if (widget.toolbarActivity[id] case final count?)
                  NavigationBadgeLabel(
                    key: ValueKey('plugin-toolbar-badge-$id'),
                    badge: NavigationBadge(count: count),
                  ),
              ],
            ),
          ),
    ];
  }

  Widget _swipeActions(
    PluginPageEntry item,
    Widget tile,
    List<PluginNavigationEntryAction> actions,
  ) {
    final open = _revealed == item.id;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final selected = widget.navigation.selected == item.id;
    final towardStart = Directionality.of(context) == TextDirection.ltr
        ? -1
        : 1;
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onSecondaryTap: () => _reveal(open ? null : item.id),
      onHorizontalDragStart: (_) => _swipeDistance = 0,
      onHorizontalDragUpdate: (details) =>
          _swipeDistance += details.delta.dx * towardStart,
      onHorizontalDragEnd: (_) {
        const threshold = 28;
        if (_swipeDistance >= threshold) _reveal(item.id);
        if (_swipeDistance <= -threshold) _reveal(null);
      },
      child: Semantics(
        customSemanticsActions: {
          for (final action in actions)
            CustomSemanticsAction(label: _label(action)): () =>
                _activate(item, action),
        },
        child: LayoutBuilder(
          builder: (context, bounds) {
            final width = (bounds.maxWidth * 0.72).clamp(
              0.0,
              96.0 * actions.length,
            );
            if (width == 0) return tile;
            return ClipRRect(
              borderRadius: BorderRadius.circular(10),
              child: Stack(
                children: [
                  Visibility(
                    visible: !open,
                    maintainSize: true,
                    maintainAnimation: true,
                    maintainState: true,
                    child: tile,
                  ),
                  if (open)
                    PositionedDirectional(
                      start: 0,
                      end: width,
                      top: 0,
                      bottom: 0,
                      child: Material(
                        color: selected
                            ? colors.secondaryContainer
                            : colors.surfaceContainerLow,
                        child: InkWell(
                          onTap: () => _reveal(null),
                          child: Padding(
                            padding: const EdgeInsets.symmetric(horizontal: 8),
                            child: Align(
                              alignment: AlignmentDirectional.centerStart,
                              child: OverflowLabel(
                                item.label,
                                key: ValueKey(
                                  'plugin-revealed-entry-${item.id}',
                                ),
                                style: theme.textTheme.titleSmall?.copyWith(
                                  color: selected
                                      ? colors.onSecondaryContainer
                                      : colors.onSurface,
                                ),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  AnimatedPositionedDirectional(
                    duration: MediaQuery.disableAnimationsOf(context)
                        ? Duration.zero
                        : const Duration(milliseconds: 150),
                    curve: Curves.easeOutCubic,
                    top: 0,
                    end: open ? 0 : -width,
                    bottom: 0,
                    width: width,
                    child: ExcludeFocus(
                      excluding: !open,
                      child: ExcludeSemantics(
                        excluding: !open,
                        child: Row(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            for (final action in actions)
                              Expanded(
                                child: FilledButton(
                                  key: ValueKey(
                                    'plugin-entry-${action.id}-${item.id}',
                                  ),
                                  style: FilledButton.styleFrom(
                                    backgroundColor: action.destructive
                                        ? colors.error
                                        : colors.primary,
                                    foregroundColor: action.destructive
                                        ? colors.onError
                                        : colors.onPrimary,
                                    padding: const EdgeInsets.symmetric(
                                      horizontal: 4,
                                    ),
                                    shape: const RoundedRectangleBorder(),
                                    tapTargetSize:
                                        MaterialTapTargetSize.shrinkWrap,
                                  ),
                                  onPressed: open
                                      ? () => _activate(item, action)
                                      : null,
                                  child: OverflowLabel(_label(action)),
                                ),
                              ),
                          ],
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            );
          },
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final navigation = widget.navigation;
    final search = widget.searchLabel;
    final filter = widget.query.trim().toLowerCase();
    final emptyPanel = widget.emptyPanel;
    final ordered = navigation.items;
    final entries = filter.isEmpty
        ? ordered
        : ordered
              .where((item) => item.label.toLowerCase().contains(filter))
              .toList();
    final showHeader = search == null || entries.isEmpty;
    final list = ListView.builder(
      key: const ValueKey('plugin-pages'),
      padding: EdgeInsets.symmetric(
        horizontal: 10,
        vertical: search == null ? 8 : 0,
      ),
      keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
      itemCount:
          entries.length + (showHeader ? 1 : 0) + (emptyPanel == null ? 0 : 1),
      itemBuilder: (context, index) {
        if (showHeader && index == 0) {
          return Padding(
            padding: const EdgeInsets.all(10),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (search == null)
                  Text(widget.label, style: theme.textTheme.titleMedium),
                if (widget.listActions case final actions?)
                  Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: actions,
                  ),
                if (entries.isEmpty)
                  Padding(
                    padding: EdgeInsets.only(top: search == null ? 8 : 0),
                    child: Text(
                      filter.isEmpty ? widget.emptyText : widget.noMatches,
                      style: theme.textTheme.bodySmall?.copyWith(
                        color: colors.onSurfaceVariant,
                      ),
                    ),
                  ),
              ],
            ),
          );
        }
        if (emptyPanel case final panel?) return panel;
        final item = entries[index - (showHeader ? 1 : 0)];
        final count = item.unreadCount ?? 0;
        final time = item.lastMessageAt?.toLocal();
        final pinned = navigation.pinned.contains(item.id);
        final title = pinned || item.group
            ? Row(
                spacing: 4,
                children: [
                  if (pinned)
                    Icon(Icons.push_pin, size: 13, color: colors.primary),
                  if (item.group)
                    Icon(
                      Icons.group_outlined,
                      key: ValueKey('conversation-group-${item.id}'),
                      size: 17,
                      color: colors.onSurfaceVariant,
                      semanticLabel: widget.groupLabel,
                    ),
                  Expanded(child: OverflowLabel(item.label)),
                ],
              )
            : OverflowLabel(item.label);
        final detail =
            widget.actionLabels['entry.${item.id}.detail'] ?? item.detail;
        final localizations = MaterialLocalizations.of(context);
        final timestamp = time == null
            ? null
            : DateUtils.isSameDay(time, DateTime.now())
            ? localizations.formatTimeOfDay(
                TimeOfDay.fromDateTime(time),
                alwaysUse24HourFormat: MediaQuery.alwaysUse24HourFormatOf(
                  context,
                ),
              )
            : localizations.formatShortDate(time);
        final subtitle = detail == null && count == 0 && item.indicator == null
            ? null
            : Row(
                spacing: 8,
                children: [
                  Expanded(
                    child: detail == null
                        ? const SizedBox.shrink()
                        : OverflowLabel(detail),
                  ),
                  if (count > 0)
                    NavigationBadgeLabel(
                      badge: NavigationBadge(count: count),
                      semanticLabel: widget.unreadLabel(count),
                    ),
                  if (item.indicator case final indicator?)
                    Icon(
                      indicator.icon.glyph,
                      size: 15,
                      key: ValueKey('entry-indicator-${item.id}'),
                      color: colors.onSurfaceVariant,
                      semanticLabel:
                          widget
                              .actionLabels['indicator.${indicator.icon.name.toLowerCase()}'] ??
                          indicator.label,
                    ),
                ],
              );
        final tile = ListTile(
          key: ValueKey('plugin-page-${item.id}'),
          minTileHeight: search == null
              ? null
              : subtitle == null
              ? 62
              : 76,
          minVerticalPadding: search == null ? null : 12,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(10),
          ),
          leading: search == null
              ? CircleAvatar(child: Text(titleInitial(item.label)))
              : PluginAvatar(
                  label: item.label,
                  radius: 18,
                  group: item.group,
                  image: widget.accountAvatar(
                    widget.navigation.accountIds[item.id],
                  ),
                ),
          title: timestamp == null
              ? title
              : Row(
                  spacing: 8,
                  children: [
                    Expanded(child: title),
                    ConstrainedBox(
                      constraints: const BoxConstraints(maxWidth: 76),
                      child: OverflowLabel(
                        timestamp,
                        textAlign: TextAlign.end,
                        style: theme.textTheme.labelSmall?.copyWith(
                          color: colors.onSurfaceVariant,
                        ),
                      ),
                    ),
                  ],
                ),
          subtitle: subtitle == null || search == null
              ? subtitle
              : Padding(
                  padding: const EdgeInsets.only(top: 4),
                  child: subtitle,
                ),
          selected: item.id == navigation.selected,
          selectedColor: search == null ? null : colors.onSecondaryContainer,
          selectedTileColor: colors.secondaryContainer,
          onTap: widget.busy
              ? null
              : () {
                  if (_revealed == item.id) {
                    _reveal(null);
                    return;
                  }
                  _reveal(null);
                  widget.onSelect(item.id);
                },
        );
        final actions = widget.busy || navigation.entryActions.isEmpty
            ? const <PluginNavigationEntryAction>[]
            : navigation.entryActions
                  .where((action) => action.items.contains(item.id))
                  .toList();
        if (actions.isNotEmpty) {
          return KeyedSubtree(
            key: ValueKey(item.id),
            child: _swipeActions(item, tile, actions),
          );
        }
        return tile;
      },
    );
    if (search == null) return list;
    return Material(
      color: colors.surfaceContainerLow,
      child: Column(
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 12, 12, 8),
            child: Row(
              spacing: 8,
              children: [
                Expanded(
                  child: _ConversationSearch(
                    label: search,
                    clearLabel: widget.clearSearchLabel,
                    query: widget.query,
                    enabled: navigation.items.isNotEmpty,
                    onChanged: widget.onSearch,
                  ),
                ),
                if (navigation.toolbarActions.isEmpty &&
                    navigation.toolbarDeclared)
                  IconButton.filledTonal(
                    key: const ValueKey("plugin-toolbar-menu"),
                    tooltip: widget.toolbarLabel,
                    onPressed: null,
                    icon: const Icon(Icons.add_rounded, size: 21),
                  ),
                if (navigation.toolbarActions.isNotEmpty)
                  MenuAnchor(
                    crossAxisUnconstrained: false,
                    alignmentOffset: const Offset(-184, 4),
                    style: const MenuStyle(
                      alignment: AlignmentDirectional.bottomEnd,
                      fixedSize: WidgetStatePropertyAll(Size.fromWidth(184)),
                    ),
                    menuChildren: deferredMenuItems(_toolbarItems),
                    builder: (context, controller, _) => IconButton.filledTonal(
                      key: const ValueKey('plugin-toolbar-menu'),
                      tooltip: widget.toolbarLabel,
                      onPressed: widget.busy
                          ? null
                          : () => controller.isOpen
                                ? controller.close()
                                : controller.open(),
                      icon: NavigationBadgeIcon(
                        offset: const Offset(5, -4),
                        badge: NavigationBadge.combine([
                          for (final value in widget.toolbarActivity.values)
                            NavigationBadge(count: value),
                        ]),
                        child: const Icon(Icons.add_rounded, size: 21),
                      ),
                    ),
                  ),
              ],
            ),
          ),
          Expanded(child: list),
        ],
      ),
    );
  }
}

class _ConversationSearch extends StatefulWidget {
  const _ConversationSearch({
    required this.label,
    required this.clearLabel,
    required this.query,
    required this.enabled,
    required this.onChanged,
  });

  final String label;
  final String clearLabel;
  final String query;
  final bool enabled;
  final ValueChanged<String> onChanged;

  @override
  State<_ConversationSearch> createState() => _ConversationSearchState();
}

class _ConversationSearchState extends State<_ConversationSearch> {
  late final _controller = TextEditingController(text: widget.query);

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return TextField(
      key: const ValueKey('plugin-page-search'),
      controller: _controller,
      enabled: widget.enabled,
      onChanged: widget.onChanged,
      textInputAction: TextInputAction.search,
      inputFormatters: [LengthLimitingTextInputFormatter(128)],
      decoration: InputDecoration(
        hintText: widget.label,
        prefixIcon: const Icon(Icons.search, size: 19),
        prefixIconConstraints: const BoxConstraints(minWidth: 36),
        suffixIcon: widget.enabled && widget.query.isNotEmpty
            ? IconButton(
                key: const ValueKey('plugin-clear-search'),
                tooltip: widget.clearLabel,
                icon: const Icon(Icons.close_rounded, size: 16),
                onPressed: () {
                  _controller.clear();
                  widget.onChanged('');
                },
              )
            : null,
        suffixIconConstraints: const BoxConstraints(minWidth: 32),
        isDense: true,
        filled: true,
        fillColor: colors.surfaceContainerHigh,
        border: OutlineInputBorder(
          borderRadius: BorderRadius.circular(12),
          borderSide: BorderSide.none,
        ),
        contentPadding: const EdgeInsets.symmetric(
          horizontal: 10,
          vertical: 12,
        ),
      ),
    );
  }
}
