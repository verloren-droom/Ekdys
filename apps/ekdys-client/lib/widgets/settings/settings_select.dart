import 'package:material_ui/material_ui.dart';

import '../client_menu_item.dart';

class SettingsSelect<T> extends StatelessWidget {
  const SettingsSelect({
    super.key,
    required this.label,
    required this.selected,
    required this.options,
    required this.onSelected,
  });

  final String label;
  final T selected;
  final List<({T value, String label, Key key})> options;
  final ValueChanged<T>? onSelected;

  @override
  Widget build(BuildContext context) {
    final width = (MediaQuery.sizeOf(context).width - 32).clamp(1.0, 184.0);
    final selectedText = options
        .firstWhere((option) => option.value == selected)
        .label;
    return MenuAnchor(
      crossAxisUnconstrained: false,
      alignmentOffset: Offset(-width, 4),
      style: MenuStyle(
        alignment: AlignmentDirectional.bottomEnd,
        fixedSize: WidgetStatePropertyAll(Size.fromWidth(width)),
      ),
      menuChildren: deferredMenuItems(
        () => [
          for (final option in options)
            Semantics(
              selected: option.value == selected,
              child: MenuItemButton(
                key: option.key,
                leadingIcon: option.value == selected
                    ? const Icon(Icons.check_rounded, size: 16)
                    : const SizedBox(width: 16),
                onPressed: onSelected == null
                    ? null
                    : () => onSelected!(option.value),
                child: Text(
                  option.label,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
            ),
        ],
      ),
      builder: (context, controller, _) => Semantics(
        label: label,
        expanded: controller.isOpen,
        child: OutlinedButton.icon(
          onPressed: onSelected == null
              ? null
              : () =>
                    controller.isOpen ? controller.close() : controller.open(),
          iconAlignment: IconAlignment.end,
          icon: Icon(
            controller.isOpen
                ? Icons.keyboard_arrow_up_rounded
                : Icons.keyboard_arrow_down_rounded,
            size: 16,
          ),
          label: Text(
            selectedText,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
          ),
        ),
      ),
    );
  }
}
