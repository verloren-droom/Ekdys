import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'plugin_popup.dart';

class PluginComposerStatus extends StatefulWidget {
  const PluginComposerStatus({
    super.key,
    required this.label,
    required this.progress,
    required this.showPercentage,
    required this.enabled,
  });

  final String label;
  final int? progress;
  final bool showPercentage, enabled;

  @override
  State<PluginComposerStatus> createState() => _PluginComposerStatusState();
}

class _PluginComposerStatusState extends State<PluginComposerStatus> {
  final _card = OverlayPortalController();
  final _focus = FocusNode();

  void _dismiss() {
    if (_card.isShowing) _card.hide();
  }

  void _toggle() {
    _focus.requestFocus();
    _card.toggle();
  }

  @override
  void didUpdateWidget(PluginComposerStatus oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!widget.enabled && _card.isShowing) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !widget.enabled) _dismiss();
      });
    }
  }

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final progress = widget.progress;
    final ring = progress == null
        ? const Icon(Icons.data_usage_rounded, size: 18)
        : SizedBox.square(
            dimension: 17,
            child: CircularProgressIndicator(
              strokeWidth: 2,
              value: progress / 10000,
              backgroundColor: colors.outlineVariant,
            ),
          );
    final onPressed = widget.enabled ? _toggle : null;
    final trigger = widget.showPercentage && progress != null
        ? TextButton(
            key: const ValueKey('plugin-composer-status'),
            focusNode: _focus,
            onPressed: onPressed,
            child: Row(
              mainAxisSize: MainAxisSize.min,
              spacing: 6,
              children: [
                ring,
                Text(
                  '${MaterialLocalizations.of(context).formatDecimal((progress / 100).round())}%',
                ),
              ],
            ),
          )
        : IconButton(
            key: const ValueKey('plugin-composer-status'),
            focusNode: _focus,
            onPressed: onPressed,
            icon: ring,
          );
    return Focus(
      canRequestFocus: false,
      onKeyEvent: (_, event) {
        if (_card.isShowing &&
            event is KeyDownEvent &&
            event.logicalKey == LogicalKeyboardKey.escape) {
          _dismiss();
          return KeyEventResult.handled;
        }
        return KeyEventResult.ignored;
      },
      child: OverlayPortal.overlayChildLayoutBuilder(
        controller: _card,
        overlayChildBuilder: (_, anchor) => Stack(
          children: [
            if (widget.enabled)
              PluginPopup(
                width: 280,
                height: 180,
                anchor: anchor,
                child: TapRegion(
                  groupId: _card,
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      borderRadius: BorderRadius.circular(14),
                      boxShadow: [
                        BoxShadow(
                          color: colors.shadow.withValues(alpha: 0.12),
                          blurRadius: 10,
                          offset: const Offset(0, 3),
                        ),
                      ],
                    ),
                    child: Material(
                      key: const ValueKey('plugin-composer-status-card'),
                      color: colors.surfaceContainerHigh,
                      shape: RoundedRectangleBorder(
                        borderRadius: BorderRadius.circular(14),
                        side: BorderSide(color: colors.outlineVariant),
                      ),
                      clipBehavior: Clip.antiAlias,
                      child: SingleChildScrollView(
                        padding: const EdgeInsets.all(14),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          mainAxisSize: MainAxisSize.min,
                          spacing: 10,
                          children: [
                            Text(
                              widget.label,
                              style: theme.textTheme.bodyMedium,
                            ),
                            if (progress != null)
                              LinearProgressIndicator(
                                value: progress / 10000,
                                minHeight: 4,
                                borderRadius: BorderRadius.circular(4),
                              ),
                          ],
                        ),
                      ),
                    ),
                  ),
                ),
              ),
          ],
        ),
        child: TapRegion(
          groupId: _card,
          onTapOutside: (_) => _dismiss(),
          child: Tooltip(
            message: widget.label,
            triggerMode: TooltipTriggerMode.manual,
            child: trigger,
          ),
        ),
      ),
    );
  }
}
