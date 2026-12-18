import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/plugin_view.dart';
import '../../bridge/plugin_attachments.dart';
import '../../local_attachment.dart';
import '../../local_media.dart';
import '../../strings.dart';
import '../../theme/theme.dart';
import '../account/account_avatar.dart';
import '../overflow_label.dart';
import 'attachment_text_preview.dart';
import 'attachment_transfer_progress.dart';
import 'plugin_avatar.dart';
import 'plugin_media_preview.dart';

const inlineImageBounds = Size(320, 184);

typedef ConversationAttachmentPreview = ({
  ui.Image? image,
  AttachmentText? text,
  LocalMedia? media,
});

class ConversationMessage extends StatelessWidget {
  const ConversationMessage({
    super.key,
    required this.items,
    required this.index,
    required this.strings,
    required this.highlighted,
    required this.onExpand,
    this.labels,
    this.account,
    this.image,
    this.onAttachmentTap,
    this.onSaveAttachment,
    this.canSaveAttachment = false,
    this.onCopyAttachment,
    this.canCopyAttachment = false,
    this.onActivatePlayer,
    this.attachmentPreview,
    this.attachmentTransfer,
    this.onQuote,
    this.onLocate,
    this.menuAction,
  });

  final List<PluginListItem> items;
  final int index;
  final ClientStrings strings;
  final bool highlighted;
  final VoidCallback onExpand;
  final Map<String, String>? labels;
  final AccountConnection? account;
  final ImageProvider? image;
  final VoidCallback? onAttachmentTap;
  final VoidCallback? onSaveAttachment;
  final bool canSaveAttachment;
  final VoidCallback? onCopyAttachment;
  final bool canCopyAttachment;
  final VoidCallback? onActivatePlayer;
  final ConversationAttachmentPreview? attachmentPreview;
  final AttachmentTransferControl? attachmentTransfer;
  final ValueChanged<PluginQuoteRange?>? onQuote;
  final VoidCallback? onLocate;
  final ContextMenuButtonItem? menuAction;

  bool get _hasAttachmentContent =>
      attachmentPreview?.image != null ||
      attachmentPreview?.text != null ||
      attachmentPreview?.media != null;

  bool _grouped(PluginListItem first, PluginListItem second) =>
      first.text != null &&
      second.text != null &&
      first.side == second.side &&
      (first.side == PluginMessageSide.outgoing || first.sender != null) &&
      (first.senderId ?? first.sender) == (second.senderId ?? second.sender) &&
      (second.time == null || first.time == second.time);

  Widget _senderAvatar(String label, double radius) {
    final owner = account;
    final item = items[index];
    if (owner != null &&
        item.side == PluginMessageSide.outgoing &&
        item.senderId != null &&
        owner.id == item.senderId &&
        owner.avatar != null) {
      return AccountAvatar(
        label: label,
        size: radius * 2,
        avatar: owner.avatar,
      );
    }
    return PluginAvatar(label: label, radius: radius, image: image);
  }

  void _showSender(BuildContext context, String name, String id) {
    showDialog<void>(
      context: context,
      builder: (context) {
        final theme = Theme.of(context);
        return AlertDialog(
          title: Text(strings.conversationSenderProfile),
          scrollable: true,
          content: ConstrainedBox(
            constraints: const BoxConstraints(minWidth: 236, maxWidth: 360),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              spacing: 12,
              children: [
                if (account case final owner?)
                  ListenableBuilder(
                    listenable: owner,
                    builder: (_, _) => _senderAvatar(name, 28),
                  )
                else
                  _senderAvatar(name, 28),
                Text(
                  name,
                  textAlign: TextAlign.center,
                  style: theme.textTheme.titleLarge,
                ),
                ListTile(
                  contentPadding: EdgeInsets.zero,
                  title: Text(strings.conversationSenderId),
                  subtitle: SelectableText(id),
                ),
              ],
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.of(context).pop(),
              child: Text(MaterialLocalizations.of(context).closeButtonLabel),
            ),
          ],
        );
      },
    );
  }

  Widget _attachmentCard(
    BuildContext context,
    PluginListItem item,
    int bytes,
    Color foreground,
  ) {
    final theme = Theme.of(context);
    final name = item.attachmentName;
    final fileName = name ?? item.text!;
    final image = attachmentPreview?.image;
    final text = attachmentPreview?.text;
    final media = attachmentPreview?.media;
    final activate = onActivatePlayer;
    final mediaFormat = attachmentMediaFormat(name ?? '');
    final hasContent = _hasAttachmentContent;
    final expanded = attachmentPreview != null;
    final action = menuAction;
    final copy = onCopyAttachment;
    final quote = onQuote;
    final save = onSaveAttachment;
    final hasMenu =
        action != null || copy != null || quote != null || save != null;
    final radius = BorderRadius.circular(12);

    final Widget content;
    final double maxWidth;
    if (image != null) {
      maxWidth = inlineImageBounds.width;
      content = LayoutBuilder(
        builder: (context, bounds) {
          final size = applyBoxFit(
            BoxFit.scaleDown,
            Size(image.width.toDouble(), image.height.toDouble()),
            Size(bounds.maxWidth, inlineImageBounds.height),
          ).destination;
          return ClipRRect(
            borderRadius: radius,
            child: RawImage(
              key: ValueKey('plugin-image-thumbnail-${item.id}'),
              image: image,
              width: size.width,
              height: size.height,
              fit: BoxFit.contain,
              filterQuality: FilterQuality.medium,
            ),
          );
        },
      );
    } else if (text != null) {
      maxWidth = 480;
      content = AttachmentTextPreview(
        text,
        unavailable: strings.attachmentUnavailable,
        key: ValueKey('plugin-attachment-text-${item.id}'),
      );
    } else if (media != null) {
      maxWidth = activate == null ? 480 : 280;
      content = activate == null
          ? ClipRRect(
              borderRadius: radius,
              child: PluginMediaPreview(
                media: media,
                format: mediaFormat!,
                strings: strings,
                loading: false,
              ),
            )
          : TextButton.icon(
              onPressed: activate,
              icon: const Icon(Icons.play_circle_outline_rounded, size: 18),
              label: Text(strings.showAttachmentPlayer),
            );
    } else {
      maxWidth = 280;
      content = _attachmentSummary(
        theme,
        fileName,
        bytes,
        foreground,
        name,
        mediaFormat,
      );
    }

    return ConstrainedBox(
      constraints: BoxConstraints(maxWidth: maxWidth),
      child: Material(
        type: MaterialType.transparency,
        child: MenuAnchor(
          key: ObjectKey(item),
          style: attachmentMenuStyle(theme.colorScheme),
          consumeOutsideTap: true,
          menuChildren: [
            if (copy != null)
              MenuItemButton(
                onPressed: canCopyAttachment ? copy : null,
                leadingIcon: const Icon(Icons.copy_rounded, size: 18),
                child: Text(MaterialLocalizations.of(context).copyButtonLabel),
              ),
            if (quote != null)
              MenuItemButton(
                onPressed: () => quote(null),
                leadingIcon: const Icon(Icons.format_quote_rounded, size: 18),
                child: Text(strings.conversationQuoteMessage),
              ),
            if (save != null)
              MenuItemButton(
                onPressed: canSaveAttachment ? save : null,
                leadingIcon: const Icon(Icons.save_alt_rounded, size: 18),
                child: Text(strings.saveAttachmentAs),
              ),
            if (action != null)
              MenuItemButton(
                onPressed: action.onPressed,
                leadingIcon: const SizedBox.square(dimension: 18),
                child: Text(action.label ?? ''),
              ),
          ],
          builder: (context, controller, _) {
            void showActions([Offset? pointer]) {
              if (ModalRoute.of(context)?.isCurrent != true ||
                  controller.isOpen) {
                return;
              }
              final anchor = context.findRenderObject() as RenderBox;
              controller.open(
                position: pointer == null
                    ? null
                    : anchor.globalToLocal(pointer),
              );
            }

            final card = Semantics(
              label: hasContent ? fileName : null,
              expanded: image == null && onAttachmentTap != null
                  ? expanded
                  : null,
              child: InkWell(
                key: ValueKey('plugin-attachment-${item.id}'),
                onTap: !hasContent || image != null ? onAttachmentTap : null,
                onLongPress: hasMenu ? showActions : null,
                onSecondaryTapUp: hasMenu
                    ? (details) => showActions(details.globalPosition)
                    : null,
                borderRadius: radius,
                child: content,
              ),
            );
            final controls = text != null || media != null
                ? Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      card,
                      Align(
                        alignment: AlignmentDirectional.centerEnd,
                        child: IconButton(
                          key: ValueKey(
                            'plugin-attachment-collapse-${item.id}',
                          ),
                          tooltip: strings.collapseAttachment,
                          onPressed: onAttachmentTap,
                          style: IconButton.styleFrom(
                            minimumSize: const Size.square(40),
                            tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                            visualDensity: VisualDensity.standard,
                            foregroundColor: theme.colorScheme.onSurfaceVariant,
                          ),
                          icon: const Icon(
                            Icons.keyboard_arrow_up_rounded,
                            size: 18,
                          ),
                        ),
                      ),
                    ],
                  )
                : card;
            return hasMenu
                ? CallbackShortcuts(
                    bindings: {
                      const SingleActivator(LogicalKeyboardKey.contextMenu):
                          showActions,
                      const SingleActivator(
                        LogicalKeyboardKey.f10,
                        shift: true,
                      ): showActions,
                    },
                    child: controls,
                  )
                : controls;
          },
        ),
      ),
    );
  }

  Widget _attachmentSummary(
    ThemeData theme,
    String fileName,
    int bytes,
    Color foreground,
    String? name,
    LocalMediaFormat? mediaFormat,
  ) {
    final size = strings.storageSize(bytes);
    final detailStyle = theme.textTheme.labelSmall?.copyWith(
      color: foreground.withValues(alpha: 0.78),
    );
    final symbol = attachmentImageFormat(name) != null
        ? Icons.image_outlined
        : switch (mediaFormat) {
            LocalMediaFormat.audio => Icons.audiotrack_rounded,
            LocalMediaFormat.video => Icons.play_circle_outline_rounded,
            null => Icons.insert_drive_file_outlined,
          };
    Widget summary(AttachmentTransferControl? control) {
      final progress = control?.progress;
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          spacing: 10,
          children: [
            if (control != null && progress != null)
              AttachmentTransferIcon(
                strings: strings,
                control: control,
                progress: progress,
                total: bytes,
                color: foreground,
              )
            else
              DecoratedBox(
                decoration: BoxDecoration(
                  color: foreground.withValues(alpha: 0.08),
                  borderRadius: BorderRadius.circular(7),
                ),
                child: SizedBox.square(
                  dimension: 32,
                  child: Icon(symbol, size: 19, color: foreground),
                ),
              ),
            Flexible(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 2,
                children: [
                  Text(
                    fileName,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: theme.textTheme.labelMedium?.copyWith(
                      color: foreground,
                    ),
                  ),
                  Text(
                    progress == null
                        ? size
                        : attachmentTransferDetail(strings, progress, bytes),
                    style: detailStyle,
                  ),
                  if (attachmentPreview != null)
                    Text(
                      strings.attachmentReceivedWithoutPreview,
                      style: detailStyle,
                    ),
                ],
              ),
            ),
          ],
        ),
      );
    }

    final control = attachmentTransfer;
    return control == null
        ? summary(null)
        : ListenableBuilder(
            listenable: control,
            builder: (context, _) => summary(control),
          );
  }

  @override
  Widget build(BuildContext context) {
    final item = items[index];
    final body = item.text;
    final authorLabel = labels?['item.${item.id}.sender'];
    final author = authorLabel ?? item.sender;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final key = ValueKey('plugin-item-${item.id}');
    const duration = Duration(milliseconds: 160);
    if (body == null) {
      final label = strings.conversationMessageWithdrawn;
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 4),
        child: Align(
          alignment: Alignment.center,
          child: Semantics(
            label: [?author, label, ?item.time].join(' · '),
            excludeSemantics: true,
            child: AnimatedContainer(
              key: key,
              duration: duration,
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
              decoration: BoxDecoration(
                color: highlighted ? colors.secondaryContainer : null,
                borderRadius: BorderRadius.circular(6),
              ),
              child: Text(
                authorLabel == null ? label : '$authorLabel · $label',
                textAlign: TextAlign.center,
                style: theme.textTheme.labelMedium?.copyWith(
                  color: highlighted
                      ? colors.onSecondaryContainer
                      : colors.onSurfaceVariant,
                ),
              ),
            ),
          ),
        ),
      );
    }
    final outgoing = item.side == PluginMessageSide.outgoing;
    final startsGroup = index == 0 || !_grouped(items[index - 1], item);
    final endsGroup =
        index == items.length - 1 || !_grouped(item, items[index + 1]);
    final style = ClientAppearance.of(context)
        .controlsFor(theme.brightness)['conversation'];
    final (background, foreground) = outgoing
        ? (
            style.color('outgoingBackground') ?? colors.primaryContainer,
            style.color('outgoingForeground') ?? colors.onPrimaryContainer,
          )
        : (
            style.color('incomingBackground') ?? colors.surfaceContainerHigh,
            style.color('incomingForeground') ?? colors.onSurface,
          );
    final radius = Radius.circular(
      style.number('radius') ?? (item.attachmentBytes == null ? 18 : 12),
    );
    final showsPreview = _hasAttachmentContent;
    final join = Radius.circular(radius.x / 3);
    final sender = outgoing ? null : author;
    final caption = [?sender, ?item.time].join('  ·  ');
    return LayoutBuilder(
      builder: (context, bounds) {
        final id = item.senderId;
        final hasAvatar =
            author != null &&
            (!outgoing || id != null) &&
            bounds.maxWidth >= 180;
        final avatar = hasAvatar
            ? SizedBox(
                width: 36,
                height: 36,
                child: endsGroup
                    ? Center(
                        child: id == null
                            ? _senderAvatar(author, 14)
                            : Tooltip(
                                message: strings.conversationSenderProfile,
                                child: InkWell(
                                  key: ValueKey('plugin-sender-${item.id}'),
                                  borderRadius: BorderRadius.circular(18),
                                  onTap: () => _showSender(context, author, id),
                                  child: Padding(
                                    padding: const EdgeInsets.all(4),
                                    child: _senderAvatar(author, 14),
                                  ),
                                ),
                              ),
                      )
                    : null,
              )
            : null;
        return Padding(
          padding: EdgeInsets.only(top: startsGroup && index > 0 ? 13 : 3),
          child: Row(
            mainAxisAlignment: outgoing
                ? MainAxisAlignment.end
                : MainAxisAlignment.start,
            crossAxisAlignment: CrossAxisAlignment.end,
            spacing: 8,
            children: [
              if (!outgoing && avatar != null) avatar,
              Flexible(
                child: ConstrainedBox(
                  constraints: BoxConstraints(
                    maxWidth: math.min(
                      bounds.maxWidth * (showsPreview ? 0.94 : 0.78),
                      500,
                    ),
                  ),
                  child: Column(
                    crossAxisAlignment: outgoing
                        ? CrossAxisAlignment.end
                        : CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      if (startsGroup && caption.isNotEmpty)
                        Padding(
                          padding: const EdgeInsetsDirectional.fromSTEB(
                            4,
                            0,
                            4,
                            4,
                          ),
                          child: OverflowLabel(
                            caption,
                            style: theme.textTheme.labelSmall?.copyWith(
                              color: colors.onSurfaceVariant,
                            ),
                          ),
                        ),
                      AnimatedContainer(
                        key: key,
                        duration: duration,
                        padding: item.attachmentBytes == null
                            ? const EdgeInsets.symmetric(
                                horizontal: 14,
                                vertical: 9,
                              )
                            : EdgeInsets.zero,
                        decoration: BoxDecoration(
                          color: showsPreview ? null : background,
                          border: item.emphasized
                              ? Border.all(color: colors.primary, width: 2)
                              : highlighted && showsPreview
                              ? Border.all(
                                  color: colors.primary,
                                  width: 2,
                                  strokeAlign: BorderSide.strokeAlignOutside,
                                )
                              : null,
                          boxShadow: highlighted && !showsPreview
                              ? [
                                  BoxShadow(
                                    color: colors.primary.withValues(
                                      alpha: 0.68,
                                    ),
                                    spreadRadius: 2,
                                  ),
                                ]
                              : const [],
                          borderRadius: BorderRadiusDirectional.only(
                            topStart: outgoing || startsGroup ? radius : join,
                            topEnd: !outgoing || startsGroup ? radius : join,
                            bottomStart: outgoing || endsGroup ? radius : join,
                            bottomEnd: !outgoing || endsGroup ? radius : join,
                          ),
                        ),
                        child: item.attachmentBytes != null
                            ? _attachmentCard(
                                context,
                                item,
                                item.attachmentBytes!,
                                foreground,
                              )
                            : LayoutBuilder(
                                builder: (context, bounds) {
                                  final style = theme.textTheme.bodyMedium
                                      ?.copyWith(color: foreground);
                                  final highlightColor = ClientAppearance.of(
                                    context,
                                  ).highlight(theme);
                                  final text = _messagePreview(
                                    context,
                                    body,
                                    _messageSpan(
                                      body,
                                      style,
                                      item.highlights,
                                      highlightColor,
                                    ),
                                    bounds.maxWidth,
                                  );
                                  return Column(
                                    mainAxisSize: MainAxisSize.min,
                                    crossAxisAlignment:
                                        CrossAxisAlignment.start,
                                    children: [
                                      if (item.quote case final quote?)
                                        Padding(
                                          padding: const EdgeInsets.only(
                                            bottom: 6,
                                          ),
                                          child: QuotePreview(
                                            key: ValueKey(
                                              'plugin-quote-${item.id}',
                                            ),
                                            author:
                                                labels?['item.${item.id}.quote-author'] ??
                                                quote.author,
                                            text:
                                                quote.text ??
                                                strings
                                                    .conversationQuoteWithdrawn,
                                            locateLabel:
                                                strings.conversationFindQuote,
                                            onLocate: onLocate,
                                          ),
                                        ),
                                      conversationMessageText(
                                        text,
                                        strings,
                                        style: style,
                                        highlights: item.highlights,
                                        highlightColor: highlightColor,
                                        onQuote: onQuote,
                                        menuAction: menuAction,
                                      ),
                                      if (text != body)
                                        Align(
                                          alignment:
                                              AlignmentDirectional.centerEnd,
                                          child: IconButton(
                                            key: ValueKey(
                                              'plugin-expand-${item.id}',
                                            ),
                                            tooltip: strings
                                                .conversationExpandMessage,
                                            icon: const Icon(Icons.more_horiz),
                                            onPressed: onExpand,
                                          ),
                                        ),
                                    ],
                                  );
                                },
                              ),
                      ),
                    ],
                  ),
                ),
              ),
              if (outgoing && avatar != null) avatar,
            ],
          ),
        );
      },
    );
  }
}

Widget conversationMessageText(
  String text,
  ClientStrings strings, {
  TextStyle? style,
  List<PluginQuoteRange> highlights = const [],
  Color? highlightColor,
  ValueChanged<PluginQuoteRange?>? onQuote,
  ContextMenuButtonItem? menuAction,
}) {
  Widget menu(BuildContext context, EditableTextState editable) {
    final selected = _selectedQuote(text, editable.textEditingValue.selection);
    ContextMenuButtonItem quote(String label, PluginQuoteRange? range) =>
        ContextMenuButtonItem(
          label: label,
          onPressed: () {
            editable.hideToolbar();
            onQuote!(range);
          },
        );
    final anchors = editable.contextMenuAnchors;
    final items = [
      ...editable.contextMenuButtonItems,
      if (onQuote != null) quote(strings.conversationQuoteMessage, null),
      if (onQuote != null && selected != null)
        quote(strings.conversationQuoteSelection, selected),
      if (menuAction != null)
        ContextMenuButtonItem(
          label: menuAction.label,
          onPressed: () {
            editable.hideToolbar();
            menuAction.onPressed?.call();
          },
        ),
    ];
    final colors = Theme.of(context).colorScheme;
    return TextSelectionToolbar(
      anchorAbove: anchors.primaryAnchor,
      anchorBelow: anchors.secondaryAnchor ?? anchors.primaryAnchor,
      toolbarBuilder: (context, child) => Material(
        color: colors.surfaceContainerHigh,
        elevation: 4,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(12),
          side: BorderSide(color: colors.outlineVariant),
        ),
        clipBehavior: Clip.antiAlias,
        child: child,
      ),
      children: [
        for (final (index, item) in items.indexed)
          TextSelectionToolbarTextButton(
            padding: TextSelectionToolbarTextButton.getPadding(
              index,
              items.length,
            ),
            onPressed: item.onPressed,
            child: Text(
              AdaptiveTextSelectionToolbar.getButtonLabel(context, item),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
          ),
      ],
    );
  }

  return highlights.isEmpty
      ? SelectableText(text, style: style, contextMenuBuilder: menu)
      : SelectableText.rich(
          _messageSpan(text, style, highlights, highlightColor),
          contextMenuBuilder: menu,
        );
}

TextSpan _messageSpan(
  String text,
  TextStyle? style,
  List<PluginQuoteRange> highlights,
  Color? highlightColor,
) {
  if (highlights.isEmpty) return TextSpan(text: text, style: style);
  final points = text.runes.toList(growable: false);
  final spans = <TextSpan>[];
  final highlight = TextStyle(
    color: highlightColor,
    fontWeight: FontWeight.w700,
  );
  var cursor = 0;
  for (final range in highlights) {
    if (range.start >= points.length) break;
    final end = math.min(range.end, points.length);
    if (cursor < range.start) {
      spans.add(
        TextSpan(text: String.fromCharCodes(points, cursor, range.start)),
      );
    }
    spans.add(
      TextSpan(
        text: String.fromCharCodes(points, range.start, end),
        style: highlight,
      ),
    );
    cursor = end;
  }
  if (cursor < points.length) {
    spans.add(TextSpan(text: String.fromCharCodes(points, cursor)));
  }
  return TextSpan(style: style, children: spans);
}

PluginQuoteRange? _selectedQuote(String text, TextSelection selection) {
  if (!selection.isValid ||
      selection.isCollapsed ||
      selection.end > text.length) {
    return null;
  }
  try {
    final first = text.substring(0, selection.start);
    final selected = pluginInputLine(
      text.substring(selection.start, selection.end),
      maxQuotePreviewBytes,
    );
    if (selected.trim().isEmpty) return null;
    final start = first.runes.length;
    return (start: start, end: start + selected.runes.length);
  } on FormatException {
    return null;
  }
}

class QuotePreview extends StatelessWidget {
  const QuotePreview({
    super.key,
    required this.author,
    required this.text,
    this.removeLabel,
    this.onRemove,
    this.locateLabel,
    this.onLocate,
  });

  final String author;
  final String text;
  final String? removeLabel;
  final VoidCallback? onRemove;
  final String? locateLabel;
  final VoidCallback? onLocate;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final style = ClientAppearance.of(context)
        .controlsFor(theme.brightness)['conversation'];
    final accent = style.color('quoteAccent') ?? colors.primary;
    final foreground = style.color('quoteForeground') ?? colors.onSurface;
    final background =
        style.color('quoteBackground') ?? colors.surfaceContainerLow;
    final radius = BorderRadius.circular(8);
    final labels = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      spacing: 2,
      children: [
        Text(
          author,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: theme.textTheme.labelMedium?.copyWith(
            fontWeight: FontWeight.w700,
            color: foreground,
          ),
        ),
        Text(
          text,
          maxLines: 2,
          overflow: TextOverflow.ellipsis,
          style: theme.textTheme.bodySmall?.copyWith(color: foreground),
        ),
      ],
    );
    final content = DecoratedBox(
      decoration: BoxDecoration(
        border: BorderDirectional(start: BorderSide(color: accent, width: 3)),
      ),
      child: Padding(
        padding: const EdgeInsetsDirectional.fromSTEB(10, 6, 8, 6),
        child: removeLabel == null
            ? labels
            : Row(
                children: [
                  Expanded(child: labels),
                  IconButton(
                    tooltip: removeLabel,
                    onPressed: onRemove,
                    icon: const Icon(Icons.close, size: 18),
                  ),
                ],
              ),
      ),
    );
    return Material(
      color: background,
      borderRadius: radius,
      clipBehavior: Clip.antiAlias,
      child: onLocate == null
          ? content
          : Tooltip(
              message: locateLabel!,
              child: InkWell(onTap: onLocate, child: content),
            ),
    );
  }
}

/// Use the actual text scale and bubble width to preserve whole visual lines.
String _messagePreview(
  BuildContext context,
  String text,
  TextSpan span,
  double width,
) {
  const lines = 6;
  final painter = TextPainter(
    text: span,
    textDirection: Directionality.of(context),
    textScaler: MediaQuery.textScalerOf(context),
    locale: Localizations.maybeLocaleOf(context),
    maxLines: lines,
  );
  try {
    painter.layout(maxWidth: width);
    if (!painter.didExceedMaxLines) return text;
    final line = painter.computeLineMetrics().last;
    final position = painter.getPositionForOffset(
      Offset(line.left + line.width / 2, line.baseline - line.ascent / 2),
    );
    final end = painter.getLineBoundary(position).end;
    return text.substring(0, end).trimRight();
  } finally {
    painter.dispose();
  }
}
