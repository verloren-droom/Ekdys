import '../client_notice.dart';

import 'package:material_ui/material_ui.dart';

import '../../display_text.dart';
import '../../navigation/navigation_folder.dart';
import '../../strings.dart';
import '../client_menu_item.dart';
import 'navigation_entry.dart';

class FolderGraphic extends StatelessWidget {
  const FolderGraphic(this.name, {super.key});
  final String name;

  @override
  Widget build(BuildContext context) => ExcludeSemantics(
    child: SizedBox.square(
      dimension: 30,
      child: Stack(
        children: [
          const PositionedDirectional(
            start: 0,
            top: 0,
            child: Icon(Icons.filter_none_rounded, size: 30),
          ),
          PositionedDirectional(
            start: 5,
            top: 0,
            end: 1,
            bottom: 6,
            child: Center(
              child: FittedBox(
                fit: BoxFit.scaleDown,
                child: Text(
                  titleInitial(name),
                  style: TextStyle(
                    fontSize: 14,
                    height: 1,
                    fontWeight: FontWeight.w700,
                    color: IconTheme.of(context).color,
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    ),
  );
}

typedef _FolderMember = ({NavigationFolder folder, String id});

/// Only an accepted drop on the window surface removes a member. The menu
/// overlay stays above this target, so releasing back inside it leaves it intact.
class NavigationFolderDropArea extends StatelessWidget {
  const NavigationFolderDropArea({
    super.key,
    this.onRemove,
    required this.child,
  });

  final void Function(NavigationFolder folder, String member)? onRemove;
  final Widget child;

  @override
  Widget build(BuildContext context) => DragTarget<_FolderMember>(
    onWillAcceptWithDetails: (_) => onRemove != null,
    onAcceptWithDetails: (details) =>
        onRemove?.call(details.data.folder, details.data.id),
    builder: (_, _, _) => child,
  );
}

class NavigationFolderMenu extends StatelessWidget {
  const NavigationFolderMenu({
    super.key,
    required this.folder,
    required this.members,
    required this.horizontal,
    required this.editLabel,
    this.onEdit,
    required this.button,
  });
  final NavigationFolder folder;
  final List<NavigationItem> members;
  final bool horizontal;
  final String editLabel;
  final VoidCallback? onEdit;
  final Widget Function(VoidCallback open) button;

  Widget _member(BuildContext context, NavigationItem entry) {
    final icon = SizedBox.square(
      dimension: 24,
      child: FittedBox(child: NavigationGraphic.item(entry, size: 20)),
    );
    final item = NavigationMenuItem(
      key: ValueKey('folder-member-${entry.id}'),
      leading: icon,
      label: entry.label,
      badge: entry.badge,
      onPressed: entry.onPressed,
    );
    if (onEdit == null) return item;
    return LongPressDraggable<_FolderMember>(
      data: (folder: folder, id: entry.id),
      maxSimultaneousDrags: 1,
      dragAnchorStrategy: pointerDragAnchorStrategy,
      onDragCompleted: MenuController.maybeOf(context)?.close,
      feedback: Material(
        elevation: 4,
        borderRadius: BorderRadius.circular(8),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            spacing: 8,
            children: [
              icon,
              ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 156),
                child: Text(
                  entry.label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
            ],
          ),
        ),
      ),
      childWhenDragging: Opacity(opacity: 0.48, child: item),
      child: item,
    );
  }

  @override
  Widget build(BuildContext context) => MenuAnchor(
    crossAxisUnconstrained: false,
    style: MenuStyle(
      alignment: horizontal
          ? AlignmentDirectional.topStart
          : AlignmentDirectional.topEnd,
      minimumSize: const WidgetStatePropertyAll(Size(184, 0)),
      maximumSize: const WidgetStatePropertyAll(Size(264, double.infinity)),
    ),
    menuChildren: deferredMenuItems(
      () => [
        for (final entry in members)
          Builder(builder: (context) => _member(context, entry)),
        if (onEdit != null) ...[
          const Divider(height: 8),
          NavigationMenuItem(
            key: const ValueKey('edit-navigation-folder'),
            leading: const Icon(Icons.edit_outlined, size: 18),
            label: editLabel,
            onPressed: onEdit!,
          ),
        ],
      ],
    ),
    builder: (context, menu, _) {
      final anchor = button(() => menu.isOpen ? menu.close() : menu.open());
      return DragTarget<_FolderMember>(
        onWillAcceptWithDetails: (details) =>
            identical(details.data.folder, folder),
        builder: (_, _, _) => anchor,
      );
    },
  );
}

typedef FolderEdit = ({String name, List<String> members});

/// A cancelled edit never reaches the preference writer.
class NavigationFolderDialog extends StatefulWidget {
  const NavigationFolderDialog({
    super.key,
    required this.strings,
    this.previous,
    required this.memberIds,
    required this.labels,
    this.editMembers = false,
  });
  final ClientStrings strings;
  final NavigationFolder? previous;
  final List<String> memberIds;
  final Map<String, String> labels;
  final bool editMembers;

  @override
  State<NavigationFolderDialog> createState() => _NavigationFolderDialogState();
}

class _NavigationFolderDialogState extends State<NavigationFolderDialog> {
  late String _text = widget.previous?.name ?? '';
  late final _checked = widget.memberIds.toSet();
  String? _validName() {
    try {
      return NavigationFolder.validateName(_text);
    } on FormatException {
      return null;
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    Future<void> save() async {
      if (_checked.isEmpty) return;
      final name = _validName();
      if (name == null) {
        await showClientError(
          context,
          s,
          s.invalidNavigationFolderName,
          title: s.navigationFolderName,
        );
        return;
      }
      Navigator.pop<FolderEdit>(context, (
        name: name,
        members: widget.memberIds.where(_checked.contains).toList(),
      ));
    }

    return AlertDialog(
      scrollable: true,
      insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 20),
      title: Text(
        widget.previous == null
            ? s.createNavigationFolder
            : s.editNavigationFolder,
      ),
      content: SizedBox(
        width: 340,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            TextFormField(
              key: const ValueKey('navigation-folder-name'),
              initialValue: _text,
              autofocus: true,
              maxLength: 24,
              onChanged: (value) => setState(() => _text = value),
              onFieldSubmitted: (_) => save(),
              decoration: InputDecoration(labelText: s.navigationFolderName),
            ),
            if (widget.editMembers)
              for (final id in widget.memberIds)
                if (widget.labels[id] case final label?)
                  CheckboxListTile(
                    key: ValueKey('folder-include-$id'),
                    contentPadding: EdgeInsets.zero,
                    dense: true,
                    title: Text(label),
                    value: _checked.contains(id),
                    onChanged: (checked) => setState(() {
                      if (checked == true) {
                        _checked.add(id);
                      } else {
                        _checked.remove(id);
                      }
                    }),
                  ),
          ],
        ),
      ),
      actions: [
        if (widget.editMembers)
          TextButton(
            key: const ValueKey('dissolve-navigation-folder'),
            onPressed: () => Navigator.pop<FolderEdit>(context, (
              name: '',
              members: <String>[],
            )),
            child: Text(s.dissolveNavigationFolder),
          ),
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(s.cancel),
        ),
        FilledButton(
          key: const ValueKey('save-navigation-folder'),
          onPressed: _checked.isEmpty || _text.isEmpty ? null : save,
          child: Text(s.save),
        ),
      ],
    );
  }
}
