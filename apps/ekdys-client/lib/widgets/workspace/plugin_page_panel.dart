import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_view.dart';
import '../overflow_label.dart';
import '../review/text_patch.dart';
import 'plugin_action_icon.dart';
import 'plugin_page_text.dart';

/// A bounded reading column with persistent controls for independent plugin pages.
class PluginPagePanel extends StatelessWidget {
  const PluginPagePanel({
    super.key,
    required this.view,
    required this.reviewLabel,
    this.review,
    this.reopenReview,
    required this.text,
    required this.busy,
    required this.waitingLabel,
    required this.actionMenuLabel,
    this.pending,
    this.stopRequest,
    required this.editor,
    required this.onAction,
    required this.labels,
  });
  final PluginView view;
  final String reviewLabel;
  final void Function(String, TextPatch)? review;
  final VoidCallback? reopenReview;
  final String text;
  final String waitingLabel;
  final String actionMenuLabel;
  final String? pending;
  final ({String label, VoidCallback onPressed})? stopRequest;
  final bool busy;
  final Widget? editor;
  final ValueChanged<PluginAction> onAction;
  final Map<String, String>? labels;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context),
        colors = theme.colorScheme,
        type = theme.textTheme;
    final page = view.page!;
    final title = labels?['page.title'] ?? page.title;
    final detail = labels?['page.detail'] ?? page.detail;
    final notice = labels?['page.notice'] ?? page.notice;
    final back = view.actions.where((a) => a.id == page.backAction).firstOrNull;
    final header = view.actions
        .where((a) => a.id == page.headerAction)
        .firstOrNull;
    final actions = view.actions
        .where((a) => a != header && a != back && a.id != page.composerAction)
        .toList();
    final hasComposer = page.compose && editor != null;
    String label(PluginAction a) => labels?['action.${a.id}'] ?? a.label;
    VoidCallback? invoke(PluginAction a) => busy ? null : () => onAction(a);
    Widget toolbar(PluginAction a, IconData icon) => IconButton(
      key: ValueKey('action-${a.id}'),
      tooltip: label(a),
      onPressed: invoke(a),
      icon: Icon(icon, size: 20),
    );
    Widget column(Widget child, {double width = 700}) => Align(
      alignment: Alignment.topCenter,
      child: ConstrainedBox(
        constraints: BoxConstraints(maxWidth: width),
        child: SizedBox(width: double.infinity, child: child),
      ),
    );
    Widget primary(PluginAction a) => FilledButton.icon(
      key: ValueKey('action-${a.id}'),
      onPressed: invoke(a),
      icon: Icon(a.icon?.glyph ?? Icons.arrow_forward_rounded, size: 17),
      label: Text(label(a)),
    );
    Widget option(PluginAction a) => ListTile(
      key: ValueKey('action-${a.id}'),
      enabled: !busy,
      leading: a.icon == null
          ? null
          : Icon(a.icon!.glyph, size: 19, color: colors.onSurfaceVariant),
      title: Text(
        label(a),
        style: type.bodyLarge,
        maxLines: 2,
        overflow: TextOverflow.ellipsis,
      ),
      trailing: const Icon(Icons.chevron_right_rounded, size: 18),
      contentPadding: const EdgeInsets.symmetric(horizontal: 16),
      onTap: invoke(a),
    );
    Widget feedback(String note) => Semantics(
      liveRegion: true,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: 8,
        children: [
          Icon(
            Icons.info_outline_rounded,
            size: 17,
            color: colors.onSurfaceVariant,
          ),
          Expanded(
            child: Text(
              note,
              style: type.bodySmall?.copyWith(
                color: colors.onSurfaceVariant,
                height: 1.55,
              ),
            ),
          ),
        ],
      ),
    );
    return LayoutBuilder(
      builder: (context, bounds) {
        final compact = bounds.maxWidth < 480;
        final short = bounds.maxHeight < 320;
        final inset = compact ? 16.0 : 32.0;
        final empty = page.compose && view.items.isEmpty && pending == null;
        final hasContent =
            text.isNotEmpty || view.items.isNotEmpty || editor != null;
        final pinNotice = hasComposer && !short;
        final body = Column(
          crossAxisAlignment: empty
              ? CrossAxisAlignment.center
              : CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            if (page.compose && !pinNotice && notice != null && pending == null)
              Padding(
                padding: const EdgeInsets.only(bottom: 12),
                child: feedback(notice),
              ),
            if (empty) ...[
              DecoratedBox(
                decoration: BoxDecoration(
                  color: colors.primaryContainer,
                  borderRadius: BorderRadius.circular(15),
                ),
                child: Padding(
                  padding: const EdgeInsets.all(14),
                  child: Icon(
                    Icons.forum_outlined,
                    color: colors.onPrimaryContainer,
                    size: 28,
                  ),
                ),
              ),
              const SizedBox(height: 18),
            ],
            if (page.compose && !empty)
              for (final message
                  in pending == null
                      ? view.items.map(
                          (item) => labels?['item.${item.id}'] ?? item.text!,
                        )
                      : [pending!])
                Align(
                  alignment: AlignmentDirectional.centerEnd,
                  child: Container(
                    constraints: BoxConstraints(
                      maxWidth: (bounds.maxWidth - inset * 2).clamp(0, 470),
                    ),
                    margin: EdgeInsets.only(bottom: compact ? 14 : 20),
                    padding: const EdgeInsets.symmetric(
                      horizontal: 16,
                      vertical: 11,
                    ),
                    decoration: BoxDecoration(
                      color: colors.surfaceContainerHighest,
                      borderRadius: BorderRadius.circular(16),
                    ),
                    child: SelectableText(
                      message,
                      style: type.bodyLarge?.copyWith(height: 1.55),
                    ),
                  ),
                ),
            if (page.compose && !empty) ...[
              Row(
                spacing: 8,
                children: [
                  Icon(Icons.forum_outlined, color: colors.primary, size: 16),
                  Flexible(
                    child: Semantics(
                      liveRegion: pending != null,
                      child: OverflowLabel(
                        pending == null ? title : waitingLabel,
                        style: type.labelLarge?.copyWith(
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                    ),
                  ),
                  if (pending != null)
                    const SizedBox.square(
                      dimension: 14,
                      child: CircularProgressIndicator(strokeWidth: 2),
                    ),
                ],
              ),
              const SizedBox(height: 8),
            ],
            if (page.compose && !empty && pending == null)
              PluginPageText(
                text,
                key: const ValueKey('plugin-text'),
                review: review,
                reviewLabel: reviewLabel,
              )
            else if (text.isNotEmpty && pending == null)
              SelectableText(
                text,
                key: const ValueKey('plugin-text'),
                textAlign: empty ? TextAlign.center : TextAlign.start,
                style:
                    (bounds.maxWidth < 380
                            ? type.titleLarge
                            : type.headlineSmall)
                        ?.copyWith(
                          fontWeight: FontWeight.w600,
                          letterSpacing: -.45,
                        ),
              ),
            if (!page.compose && view.items.isNotEmpty) ...[
              const SizedBox(height: 12),
              for (final item in view.items)
                Padding(
                  padding: const EdgeInsets.only(bottom: 4),
                  child: SelectableText(
                    labels?['item.${item.id}'] ?? item.text!,
                    style: type.bodyMedium?.copyWith(
                      color: colors.onSurfaceVariant,
                      height: 1.5,
                    ),
                  ),
                ),
            ],
            if (!page.compose && editor != null) ...[
              const SizedBox(height: 20),
              editor!,
            ],
            if (!hasComposer && actions.isNotEmpty) ...[
              if (hasContent) const SizedBox(height: 16),
              if (page.compose || (actions.length == 1 && editor != null))
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  alignment: empty ? WrapAlignment.center : WrapAlignment.start,
                  children: [
                    primary(actions.first),
                    for (final a in actions.skip(1))
                      OutlinedButton.icon(
                        key: ValueKey('action-${a.id}'),
                        onPressed: invoke(a),
                        icon: Icon(
                          a.icon?.glyph ?? Icons.chevron_right_rounded,
                          size: 17,
                        ),
                        label: Text(label(a)),
                      ),
                  ],
                )
              else
                Material(
                  color: colors.surfaceContainerLow,
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(14),
                    side: BorderSide(color: colors.outlineVariant),
                  ),
                  clipBehavior: Clip.antiAlias,
                  child: Column(
                    children: [
                      for (final (i, a) in actions.indexed) ...[
                        if (i != 0)
                          Divider(
                            height: 1,
                            indent: 16,
                            color: colors.outlineVariant,
                          ),
                        option(a),
                      ],
                    ],
                  ),
                ),
            ],
            if (!page.compose && notice != null) ...[
              const SizedBox(height: 16),
              feedback(notice),
            ],
          ],
        );
        return ColoredBox(
          color: colors.surface,
          child: Column(
            children: [
              Padding(
                padding: EdgeInsetsDirectional.fromSTEB(
                  back == null ? inset : 8,
                  compact || short ? 4 : 8,
                  12,
                  compact || short ? 4 : 8,
                ),
                child: Row(
                  spacing: 10,
                  children: [
                    if (back != null)
                      toolbar(back, Icons.arrow_back_rounded)
                    else
                      Icon(
                        page.compose
                            ? Icons.forum_outlined
                            : Icons.tune_rounded,
                        size: 20,
                        color: colors.primary,
                      ),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Semantics(
                            header: true,
                            child: OverflowLabel(
                              title,
                              style: type.titleMedium?.copyWith(
                                fontWeight: FontWeight.w600,
                              ),
                            ),
                          ),
                          if (detail != null)
                            OverflowLabel(
                              detail,
                              style: type.bodySmall?.copyWith(
                                color: colors.onSurfaceVariant,
                              ),
                            ),
                        ],
                      ),
                    ),
                    if (reopenReview != null && hasComposer)
                      IconButton(
                        onPressed: busy ? null : reopenReview,
                        tooltip: reviewLabel,
                        icon: const Icon(Icons.difference_outlined, size: 20),
                      ),
                    if (short && hasComposer)
                      if (stopRequest case final stop?)
                        IconButton(
                          tooltip: stop.label,
                          onPressed: stop.onPressed,
                          icon: const Icon(Icons.stop_rounded),
                        )
                      else if (actions.isNotEmpty)
                        PopupMenuButton<PluginAction>(
                          tooltip: actionMenuLabel,
                          enabled: !busy,
                          itemBuilder: (_) => [
                            for (final action in actions)
                              PopupMenuItem(
                                key: ValueKey('action-${action.id}'),
                                value: action,
                                child: Text(label(action)),
                              ),
                          ],
                          onSelected: onAction,
                        ),
                    if (header != null)
                      toolbar(
                        header,
                        header.icon?.glyph ?? Icons.more_horiz_rounded,
                      ),
                  ],
                ),
              ),
              Divider(height: 1, color: colors.outlineVariant),
              Expanded(
                child: LayoutBuilder(
                  builder: (context, area) {
                    final top = empty || short ? 12.0 : (compact ? 14.0 : 24.0);
                    return SingleChildScrollView(
                      key: PageStorageKey((page.compose, page.title)),
                      padding: EdgeInsets.fromLTRB(inset, top, inset, 18),
                      child: ConstrainedBox(
                        constraints: BoxConstraints(
                          minHeight: empty
                              ? (area.maxHeight - top - 18).clamp(
                                  0,
                                  double.infinity,
                                )
                              : 0,
                        ),
                        child: Align(
                          alignment: empty
                              ? Alignment.center
                              : Alignment.topCenter,
                          child: column(body, width: page.compose ? 700 : 560),
                        ),
                      ),
                    );
                  },
                ),
              ),
              if (pinNotice && notice != null && pending == null)
                Padding(
                  padding: EdgeInsets.symmetric(horizontal: inset, vertical: 6),
                  child: column(feedback(notice)),
                ),
              if (hasComposer)
                SafeArea(
                  top: false,
                  child: Padding(
                    padding: EdgeInsets.fromLTRB(
                      inset,
                      6,
                      inset,
                      compact || short ? 8 : 16,
                    ),
                    child: column(
                      Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          if (!short &&
                              (stopRequest != null || actions.isNotEmpty))
                            SingleChildScrollView(
                              scrollDirection: Axis.horizontal,
                              child: Row(
                                spacing: 8,
                                children: [
                                  if (stopRequest case final stop?)
                                    OutlinedButton.icon(
                                      onPressed: stop.onPressed,
                                      icon: const Icon(Icons.stop_rounded),
                                      label: Text(stop.label),
                                    )
                                  else
                                    for (final action in actions)
                                      TextButton.icon(
                                        key: ValueKey('action-${action.id}'),
                                        onPressed: invoke(action),
                                        icon: action.icon == null
                                            ? null
                                            : Icon(
                                                action.icon!.glyph,
                                                size: 17,
                                              ),
                                        label: Text(label(action)),
                                      ),
                                ],
                              ),
                            ),
                          editor!,
                        ],
                      ),
                      width: 900,
                    ),
                  ),
                ),
            ],
          ),
        );
      },
    );
  }
}
