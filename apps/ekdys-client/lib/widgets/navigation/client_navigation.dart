import 'dart:ui' show PointerDeviceKind;

import 'package:material_ui/material_ui.dart';

import '../client_menu_item.dart';
import '../../strings.dart';
import '../../layout_order.dart';
import '../../navigation/navigation_folder.dart';
import '../../navigation/navigation_badge.dart';
import 'navigation_folder_menu.dart';
import '../../account/account_action.dart';
import '../../account/account_avatar.dart';
import '../../theme/theme.dart';
import '../account/account_entry.dart';
import 'navigation_entry.dart';
import '../ordered_control.dart';
import '../resize_edge.dart';

enum NavigationGroup { plugin, builtIn }

class ClientNavigation extends StatelessWidget {
  const ClientNavigation({
    super.key,
    required this.strings,
    required this.onAccountAction,
    this.onUserDetails,
    this.avatar,
    this.accountAction = AccountAction.signIn,
    this.accountBadge,
    required this.builtInEntries,
    this.pluginEntries = const [],
    this.horizontal = false,
    this.compact = true,
    this.builtInOrder = const [],
    this.pluginOrder = const [],
    this.onOrderChanged,
    this.folders = const [],
    this.registeredPluginIds,
    this.onEditFolder,
    this.isPinned,
    this.onPin,
    this.onDetach,
    this.pluginActions,
    this.sidebarWidth,
    this.sidebarDragging = false,
    this.onResizeSidebar,
    this.onResizeEnd,
  });
  final ClientStrings strings;
  final List<NavigationItem> builtInEntries;
  final List<NavigationItem> pluginEntries;
  final bool horizontal;
  final bool compact;
  final VoidCallback onAccountAction;
  final VoidCallback? onUserDetails;
  final AccountAvatarImage? avatar;
  final AccountAction accountAction;
  final NavigationBadge? accountBadge;

  final List<String> builtInOrder;
  final List<String> pluginOrder;
  final void Function(NavigationGroup group, List<String> order)?
  onOrderChanged;
  final List<NavigationFolder> folders;
  final Iterable<String>? registeredPluginIds;
  final void Function(
    NavigationFolder? previous,
    NavigationFolder? replacement,
  )?
  onEditFolder;
  final bool Function(String)? isPinned;
  final void Function(String id, bool pinned)? onPin;
  final ValueChanged<NavigationItem>? onDetach;
  final List<PopupMenuEntry<VoidCallback>> Function(BuildContext, String)?
  pluginActions;
  final double? sidebarWidth;
  final bool sidebarDragging;
  final ValueChanged<double>? onResizeSidebar;
  final ValueChanged<bool>? onResizeEnd;

  @override
  Widget build(BuildContext context) {
    List<NavigationItem> sorted(
      List<NavigationItem> entries,
      List<String> saved,
    ) {
      final ordered = orderedItems(entries, saved, (item) => item.id);
      final pinned = isPinned;
      if (pinned == null) return ordered;
      final first = <NavigationItem>[];
      final rest = <NavigationItem>[];
      for (final entry in ordered) {
        (pinned(entry.id) ? first : rest).add(entry);
      }
      return first..addAll(rest);
    }

    final navigationFolders =
        <String, ({NavigationFolder folder, List<NavigationItem> members})>{};
    var topLevel = pluginEntries;
    if (folders.isNotEmpty) {
      final byId = {for (final entry in pluginEntries) entry.id: entry};
      final catalogue = registeredPluginIds?.toSet() ?? byId.keys.toSet();
      final grouped = <String>{};
      for (final folder in folders) {
        final installed = folder.members.where(catalogue.contains);
        final visible = [for (final id in installed) ?byId[id]];
        if (visible.isEmpty) continue;
        final anchor = installed.first;
        navigationFolders[anchor] = (folder: folder, members: visible);
        byId.putIfAbsent(
          anchor,
          () => NavigationItem(
            id: anchor,
            label: folder.name,
            onPressed: visible.first.onPressed,
          ),
        );
        grouped.addAll(installed.skip(1));
      }
      topLevel = [
        for (final id in catalogue)
          if (!grouped.contains(id)) ?byId[id],
      ];
    }
    final orderedPlugins = sorted(topLevel, pluginOrder);
    final orderedBuiltIns = sorted(builtInEntries, builtInOrder);
    final opensUserPage =
        !horizontal &&
        accountAction == AccountAction.signOut &&
        onUserDetails != null;
    final colors = Theme.of(context).colorScheme;
    final theme = ClientAppearance.of(context);
    final appearance = theme.navigation;
    final width =
        sidebarWidth ??
        (compact ? appearance.compactSidebarWidth : appearance.sidebarWidth);
    final scrolling = ScrollConfiguration.of(context).copyWith(
      dragDevices: {
        ...ScrollConfiguration.of(context).dragDevices,
        PointerDeviceKind.mouse,
      },
    );
    ({List<NavigationItem> direct, List<NavigationItem> overflow}) arrange(
      int available,
    ) {
      if (available <= 0) return (direct: const [], overflow: orderedBuiltIns);
      if (available >= orderedBuiltIns.length) {
        return (direct: orderedBuiltIns, overflow: const []);
      }
      return (
        direct: orderedBuiltIns.sublist(0, available),
        overflow: orderedBuiltIns.sublist(available),
      );
    }

    Future<void> editFolder(
      NavigationFolder? previous,
      List<String> ids, {
      bool editMembers = false,
    }) async {
      final save = onEditFolder;
      if (save == null) return;
      final result = await showDialog<FolderEdit>(
        context: context,
        builder: (_) => NavigationFolderDialog(
          previous: previous,
          strings: strings,
          memberIds: ids,
          editMembers: editMembers,
          labels: {for (final item in pluginEntries) item.id: item.label},
        ),
      );
      if (context.mounted && result != null) {
        save(
          previous,
          result.members.isEmpty
              ? null
              : NavigationFolder(result.name, result.members),
        );
      }
    }

    Widget entryContent(NavigationItem item, NavigationFolder? folder) {
      final entries = navigationFolders[item.id]?.members;
      Widget button(VoidCallback open) => NavigationEntry(
        tooltipTriggerMode: TooltipTriggerMode.manual,
        key: ValueKey(
          folder == null
              ? 'navigation-${item.id}'
              : 'navigation-folder-${item.id}',
        ),
        pinnedLabel: isPinned?.call(item.id) == true
            ? strings.navigationPinned
            : null,
        leading: folder == null
            ? NavigationGraphic.item(
                item,
                size: theme.images.containsKey(item.id)
                    ? appearance.iconSize
                    : item.logo != null
                    ? (appearance.iconSize * 1.4).clamp(0, 32).toDouble()
                    : item.icon == null
                    ? 30
                    : appearance.iconSize,
              )
            : FolderGraphic(folder.name),
        label: folder?.name ?? item.label,
        onPressed: open,
        compact: compact,
        stacked: horizontal,
        selected: entries?.any((member) => member.selected) ?? item.selected,
        badge: entries == null
            ? item.badge
            : NavigationBadge.combine(entries.map((member) => member.badge)),
      );
      if (folder == null) return button(item.onPressed);
      return NavigationFolderMenu(
        members: entries!,
        horizontal: horizontal,
        editLabel: strings.editNavigationFolder,
        folder: folder,
        onEdit: onEditFolder == null
            ? null
            : () => editFolder(folder, folder.members, editMembers: true),
        button: button,
      );
    }

    Widget shortcut(NavigationItem item, NavigationGroup group) {
      final plugin = group == NavigationGroup.plugin;
      final entries = plugin ? orderedPlugins : orderedBuiltIns;
      final saved = plugin ? pluginOrder : builtInOrder;
      final folder = plugin ? navigationFolders[item.id]?.folder : null;
      final groupable = plugin && onEditFolder != null;

      final pin = onPin;
      final pinned = isPinned?.call(item.id) ?? false;
      final managesPlugin = plugin && folder == null && pluginActions != null;
      final menuAvailable = pin != null || managesPlugin;
      Future<void> showEntryMenu(Offset position) async {
        final selected = await showOrderedControlMenu<VoidCallback>(
          context,
          position,
          [
            if (pin != null)
              clientMenuItem(
                context,
                () => pin(item.id, !pinned),
                pinned ? Icons.push_pin : Icons.push_pin_outlined,
                pinned ? strings.unpinNavigation : strings.pinNavigation,
                key: 'navigation-pin-entry',
                height: 40,
              ),
            if (managesPlugin) ...pluginActions!(context, item.id),
          ],
        );
        if (context.mounted) selected?.call();
      }

      return OrderedControl(
        key: ValueKey((group, item.id)),
        scope: group,
        id: item.id,
        axis: horizontal ? Axis.horizontal : Axis.vertical,
        radius: appearance.radius,
        onDropOnSelf: menuAvailable ? showEntryMenu : null,
        feedbackWidth: horizontal ? appearance.itemWidth : width - 24,
        onDropOutside: onDetach == null || !plugin || folder != null
            ? null
            : (position) {
                final render = context.findRenderObject();
                if (render is RenderBox &&
                    !(Offset.zero & render.size).contains(
                      render.globalToLocal(position),
                    )) {
                  onDetach!(item);
                }
              },
        canCombine: groupable
            ? (source) => !navigationFolders.containsKey(source)
            : null,
        onCombine: groupable
            ? (source, target) {
                if (folder == null) {
                  editFolder(null, [target, source]);
                } else {
                  onEditFolder!(
                    folder,
                    NavigationFolder(folder.name, [...folder.members, source]),
                  );
                }
              }
            : null,
        onInsert: groupable
            ? (source, target, after) {
                final next = moveItem(
                  saved,
                  (registeredPluginIds ??
                          pluginEntries.map((entry) => entry.id))
                      .toList(),
                  source,
                  target,
                  after: after,
                );
                if (next != null) onOrderChanged?.call(group, next);
              }
            : null,
        onMove: groupable || onOrderChanged == null || entries.length < 2
            ? null
            : (source, target) {
                final next = moveItem(
                  saved,
                  [for (final entry in entries) entry.id],
                  source,
                  target,
                );
                if (next != null) onOrderChanged!(group, next);
              },
        child: GestureDetector(
          onSecondaryTapUp: menuAvailable
              ? (details) => showEntryMenu(details.globalPosition)
              : null,
          child: entryContent(item, folder),
        ),
      );
    }

    Widget account(List<NavigationItem> menuEntries) => AccountEntry(
      strings: strings,
      compact: compact,
      onAccountAction: onAccountAction,
      onUserDetails: onUserDetails,
      openDetailsDirectly: opensUserPage,
      avatar: avatar,
      accountAction: accountAction,
      badge: accountBadge,
      sidebar: !horizontal,
      stacked: horizontal,
      entries: menuEntries,
    );
    if (horizontal) {
      return DecoratedBox(
        key: const ValueKey('bottom-navigation'),
        position: DecorationPosition.foreground,
        decoration: BoxDecoration(
          border: Border(top: BorderSide(color: colors.outline)),
        ),
        child: Material(
          color: colors.surfaceContainerLow,
          child: SafeArea(
            top: false,
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
              child: LayoutBuilder(
                builder: (context, bounds) {
                  final slotWidth = appearance.itemWidth;
                  final slots = ((bounds.maxWidth - slotWidth) / slotWidth)
                      .floor();
                  final placement = arrange(slots - orderedPlugins.length);
                  final count = orderedPlugins.length + placement.direct.length;
                  final scrolls = count > slots;
                  Widget shortcutAt(int index) => index < orderedPlugins.length
                      ? shortcut(orderedPlugins[index], NavigationGroup.plugin)
                      : shortcut(
                          placement.direct[index - orderedPlugins.length],
                          NavigationGroup.builtIn,
                        );
                  return Row(
                    mainAxisAlignment: scrolls
                        ? MainAxisAlignment.start
                        : MainAxisAlignment.spaceBetween,
                    children: [
                      if (scrolls)
                        Expanded(
                          child: ScrollConfiguration(
                            behavior: scrolling,
                            child: SizedBox(
                              height: NavigationEntry.heightFor(
                                context,
                                stacked: true,
                              ),
                              child: ListView.builder(
                                key: const ValueKey('navigation-shortcuts'),
                                primary: false,
                                scrollDirection: Axis.horizontal,
                                itemExtent: slotWidth,
                                itemCount: count,
                                itemBuilder: (_, index) => shortcutAt(index),
                              ),
                            ),
                          ),
                        )
                      else ...[
                        if (count == 0) const Spacer(),
                        for (var i = 0; i < count; i++)
                          SizedBox(width: slotWidth, child: shortcutAt(i)),
                      ],
                      SizedBox(
                        width: slotWidth,
                        child: account(placement.overflow),
                      ),
                    ],
                  );
                },
              ),
            ),
          ),
        ),
      );
    }
    Widget entry(Widget child) => Padding(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
      child: child,
    );
    final sidebar = AnimatedSize(
      duration: sidebarDragging || MediaQuery.disableAnimationsOf(context)
          ? Duration.zero
          : Duration(milliseconds: appearance.animationMs),
      curve: Curves.easeOutCubic,
      alignment: AlignmentDirectional.topStart,
      child: SizedBox(
        width: width,
        child: DecoratedBox(
          position: DecorationPosition.foreground,
          decoration: BoxDecoration(
            border: BorderDirectional(
              end: BorderSide(color: colors.outlineVariant),
            ),
          ),
          child: Material(
            color: colors.surfaceContainerLow,
            child: LayoutBuilder(
              builder: (context, bounds) {
                final rowHeight =
                    NavigationEntry.heightFor(context, compact: compact) + 8;
                final slots = ((bounds.maxHeight - 28) / rowHeight).floor() - 1;
                final builtInsFit =
                    slots >=
                    orderedBuiltIns.length + (orderedPlugins.isEmpty ? 0 : 1);
                final placement = opensUserPage
                    ? arrange(builtInsFit ? orderedBuiltIns.length : 0)
                    : arrange(slots - orderedPlugins.length);
                final scrollableBuiltIns = opensUserPage
                    ? placement.overflow
                    : const <NavigationItem>[];
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    const SizedBox(height: 16),
                    Expanded(
                      child: ScrollConfiguration(
                        behavior: scrolling,
                        child: ListView.builder(
                          key: const ValueKey('navigation-shortcuts'),
                          primary: false,
                          itemExtent: rowHeight,
                          itemCount:
                              orderedPlugins.length + scrollableBuiltIns.length,
                          itemBuilder: (_, index) => entry(
                            index < orderedPlugins.length
                                ? shortcut(
                                    orderedPlugins[index],
                                    NavigationGroup.plugin,
                                  )
                                : shortcut(
                                    scrollableBuiltIns[index -
                                        orderedPlugins.length],
                                    NavigationGroup.builtIn,
                                  ),
                          ),
                        ),
                      ),
                    ),
                    for (final item in placement.direct)
                      entry(shortcut(item, NavigationGroup.builtIn)),
                    entry(
                      account(opensUserPage ? const [] : placement.overflow),
                    ),
                    const SizedBox(height: 12),
                  ],
                );
              },
            ),
          ),
        ),
      ),
    );
    final resize = onResizeSidebar;
    if (resize == null) return sidebar;
    return Stack(
      children: [
        sidebar,
        PositionedDirectional(
          top: 0,
          bottom: 0,
          end: 0,
          width: 12,
          child: ResizeEdge(
            key: const ValueKey('resize-navigation-edge'),
            highlightKey: const ValueKey('navigation-edge-highlight'),
            extent: width,
            onResize: resize,
            onEnd: onResizeEnd!,
            color:
                appearance.edgeHighlight ??
                ClientAppearance.of(context).highlight(Theme.of(context)),
            lineWidth: appearance.edgeHighlightWidth,
          ),
        ),
      ],
    );
  }
}
