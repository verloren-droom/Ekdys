import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_view.dart';
import '../overflow_label.dart';
import 'plugin_action_icon.dart';
import 'plugin_popup.dart';

/// Render the active snapshot over its compose page. Every entry uses the
/// menu revision, while the compose page supplies geometry and background only.
class PluginPageMenu extends StatefulWidget {
  const PluginPageMenu({
    super.key,
    required this.view,
    required this.localization,
    required this.closeLabel,
    required this.busy,
    required this.onAction,
    this.anchor,
  });

  final PluginView view;
  final PluginLocalization? localization;
  final String closeLabel;
  final bool busy;
  final ValueChanged<PluginAction> onAction;
  final OverlayChildLayoutInfo? anchor;

  @override
  State<PluginPageMenu> createState() => _PluginPageMenuState();
}

class _PluginPageMenuState extends State<PluginPageMenu> {
  final _focus = FocusScopeNode();

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _focus.requestFocus();
    });
  }

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final view = widget.view;
    final localization = widget.localization;
    final busy = widget.busy;
    final onAction = widget.onAction;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final type = theme.textTheme;
    final page = view.page!;
    final labels = localization?.labels;
    final closeAction = view.actions.firstWhere((a) => a.id == page.backAction);
    final header = view.actions
        .where((a) => a.id == page.headerAction)
        .firstOrNull;
    final title = labels?['page.title'] ?? page.title;
    final detail = labels?['page.detail'] ?? page.detail;
    final notice = labels?['page.notice'] ?? page.notice;
    final body = localization?.text ?? view.text;
    final close = busy ? null : () => onAction(closeAction);
    String label(PluginAction action) =>
        labels?['action.${action.id}'] ?? action.label;

    final surface = Material(
      key: const ValueKey('plugin-page-menu'),
      elevation: 8,
      color: colors.surfaceContainerHigh,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(14),
        side: BorderSide(color: colors.outlineVariant),
      ),
      clipBehavior: Clip.antiAlias,
      child: ListView(
        primary: false,
        shrinkWrap: true,
        padding: const EdgeInsets.all(8),
        children: [
          Row(
            spacing: 4,
            children: [
              Expanded(
                child: Padding(
                  padding: const EdgeInsetsDirectional.only(start: 8),
                  child: Semantics(
                    header: true,
                    child: OverflowLabel(title, style: type.titleSmall),
                  ),
                ),
              ),
              if (header != null)
                IconButton(
                  key: ValueKey('action-${header.id}'),
                  tooltip: label(header),
                  onPressed: busy ? null : () => onAction(header),
                  icon: Icon(header.icon?.glyph ?? Icons.more_horiz_rounded),
                ),
              IconButton(
                key: ValueKey('action-${closeAction.id}'),
                tooltip: widget.closeLabel,
                onPressed: close,
                icon: const Icon(Icons.close_rounded, size: 18),
              ),
            ],
          ),
          for (final text in [detail, notice, body])
            if (text != null && text.isNotEmpty)
              Padding(
                padding: const EdgeInsets.fromLTRB(8, 0, 8, 8),
                child: Text(
                  text,
                  style: type.bodySmall?.copyWith(
                    color: colors.onSurfaceVariant,
                  ),
                ),
              ),
          for (final item in view.items)
            Padding(
              padding: const EdgeInsets.fromLTRB(8, 0, 8, 8),
              child: Text(
                labels?['item.${item.id}'] ?? item.text!,
                style: type.bodySmall,
              ),
            ),
          for (final action in view.actions)
            if (action != closeAction && action != header)
              ListTile(
                key: ValueKey('action-${action.id}'),
                dense: true,
                enabled: !busy,
                selected: action.id == page.selectedAction,
                selectedColor: colors.onSecondaryContainer,
                selectedTileColor: colors.secondaryContainer,
                shape: RoundedRectangleBorder(
                  borderRadius: BorderRadius.circular(8),
                ),
                title: OverflowLabel(label(action)),
                trailing: action.id == page.selectedAction
                    ? Icon(
                        Icons.check_rounded,
                        color: colors.onSecondaryContainer,
                      )
                    : null,
                onTap: busy ? null : () => onAction(action),
              ),
        ],
      ),
    );
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) close?.call();
      },
      child: CallbackShortcuts(
        bindings: {
          const SingleActivator(LogicalKeyboardKey.escape): () => close?.call(),
        },
        child: FocusScope(
          node: _focus,
          child: BlockSemantics(
            child: Stack(
              fit: StackFit.expand,
              children: [
                ModalBarrier(
                  dismissible: close != null,
                  onDismiss: close,
                  semanticsLabel: widget.closeLabel,
                ),
                PluginPopup(
                  anchor: widget.anchor,
                  width: 360,
                  height: 400,
                  child: surface,
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}
