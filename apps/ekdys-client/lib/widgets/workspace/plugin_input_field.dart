import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_view.dart';
import '../../bridge/https_request.dart';
import '../../strings.dart';
import '../../display_text.dart';
import '../../presentation_preferences.dart';
import '../../theme/theme.dart';
import '../overflow_label.dart';
import '../resize_edge.dart';
import 'plugin_attachment_panel.dart';
import 'plugin_composer_status.dart';
import 'plugin_input_formatter.dart';

class PluginInputField extends StatefulWidget {
  const PluginInputField({
    super.key,
    required this.input,
    required this.busy,
    required this.initialText,
    this.onEdit,
    required this.submit,
    required this.suggestionSearch,
    required this.suggestionEmpty,
    this.conversationAttachment,
    required this.conversation,
    required this.compact,
    required this.availableHeight,
    required this.hasQuote,
    this.pageCompose = false,
    this.widePageCompose = false,
    this.composerAction,
    this.composerStatus,
    this.composerMenu,
    this.excerpt,
    this.onAttach,
    this.onRemove,
    required this.strings,
    required this.editorExpansion,
    required this.resizeLabel,
    this.onResizeEditor,
  });

  final PluginTextInput input;
  final bool busy;
  final String initialText;
  final ValueChanged<String>? onEdit;
  final Future<bool> Function(String) submit;
  final String suggestionSearch;
  final String suggestionEmpty;
  final ({
    String label,
    VoidCallback? onPressed,
    Future<bool> Function()? onPaste,
    VoidCallback? onFile,
  })?
  conversationAttachment;
  final bool conversation;
  final bool compact;
  final double availableHeight;
  final bool hasQuote;
  final bool pageCompose;
  final bool widePageCompose;
  final ({String id, String label, VoidCallback onPressed})? composerAction;
  final ({String label, int? progress})? composerStatus;
  final OverlayChildLayoutBuilder? composerMenu;
  final LocalExcerpt? excerpt;
  final VoidCallback? onAttach, onRemove;
  final ClientStrings strings;
  final double editorExpansion;
  final String resizeLabel;
  final Future<void> Function(double)? onResizeEditor;

  @override
  State<PluginInputField> createState() => _PluginInputFieldState();
}

class _PluginInputFieldState extends State<PluginInputField> {
  late final _controller = TextEditingController(text: widget.initialText)
    ..addListener(_inputChanged);
  final _editorFocus = FocusNode();
  late final _composeEditorKey = GlobalKey();
  late final _composerActionKey = GlobalKey();
  late final _composerStatusKey = GlobalKey();
  FocusNode? _composerActionFocus;
  final _filter = TextEditingController();
  final _suggestions = OverlayPortalController();
  final _suggestionScroll = ScrollController();
  final _suggestionSelection = ValueNotifier<String?>(null);
  final _suggestionRows = <String, GlobalKey>{};
  late final _formatter = PluginInputFormatter(() => widget.input);
  late String _lastDraft = widget.initialText;
  double? _draggedExpansion;
  bool _savingExpansion = false;
  bool _pasting = false;

  Future<void> _finishResize(bool commit) async {
    final expansion = _draggedExpansion;
    if (expansion == null || _savingExpansion) return;
    _savingExpansion = true;
    try {
      if (commit && expansion != widget.editorExpansion) {
        await widget.onResizeEditor?.call(expansion);
      }
    } finally {
      _savingExpansion = false;
      if (mounted) setState(() => _draggedExpansion = null);
    }
  }

  TextRange? _activeTrigger(TextEditingValue value) {
    final cursor = value.selection;
    if (!value.composing.isCollapsed ||
        !cursor.isValid ||
        !cursor.isCollapsed) {
      return null;
    }
    final end = cursor.end;
    final before = value.text.substring(0, end);
    final match = RegExp(r'(?:^|[\s(（，。！？、:：])(@[^\s@]*)$').firstMatch(before);
    if (match == null) return null;
    return TextRange(start: end - match.group(1)!.length, end: end);
  }

  TextEditingValue _withSuggestion(
    TextEditingValue current,
    TextRange range,
    String option,
  ) {
    final remainder = current.text.substring(range.end);
    final suffix = remainder.startsWith(' ') ? '' : ' ';
    return TextEditingValue(
      text: current.text.replaceRange(range.start, range.end, '$option$suffix'),
      selection: TextSelection.collapsed(
        offset: range.start + option.length + 1,
      ),
    );
  }

  void _insertSuggestion(String option) {
    final current = _controller.value;
    final range = _activeTrigger(current);
    if (range == null || widget.busy) return;
    final next = _withSuggestion(current, range, option);
    if (!widget.input.allowsEdit(next.text)) return;
    _controller.value = next;
    _editorFocus.requestFocus();
  }

  void _inputChanged() {
    _saveDraft();
    final range = _activeTrigger(_controller.value);
    final show = range != null && widget.input.suggestions.isNotEmpty;
    if (show == _suggestions.isShowing) return;
    _filter.clear();
    _suggestionSelection.value = null;
    _suggestionRows.clear();
    if (show) {
      _suggestions.show();
    } else {
      _suggestions.hide();
    }
  }

  void _dismissSuggestions() {
    _suggestions.hide();
    _editorFocus.requestFocus();
  }

  Widget _suggestionPopup(BuildContext context, OverlayChildLayoutInfo info) {
    final anchor = MatrixUtils.transformRect(
      info.childPaintTransform,
      Offset.zero & info.childSize,
    );
    final maxHeight = math.min(326.0, anchor.top - 14);
    final width = math.min(
      360.0,
      math.min(anchor.width, info.overlaySize.width - 16),
    );
    if (maxHeight < 84 || width < 100 || !anchor.isFinite) {
      return const SizedBox.shrink();
    }
    return Stack(
      children: [
        Positioned(
          left: anchor.left.clamp(8.0, info.overlaySize.width - width - 8),
          bottom: info.overlaySize.height - anchor.top + 6,
          width: width,
          child: ConstrainedBox(
            constraints: BoxConstraints(maxHeight: maxHeight),
            child: TextFieldTapRegion(
              groupId: _suggestions,
              child: _suggestionList(),
            ),
          ),
        ),
      ],
    );
  }

  List<PluginInputSuggestion> _matchingSuggestions(
    TextEditingValue value,
    TextRange trigger,
  ) {
    final typed = value.text
        .substring(trigger.start + 1, trigger.end)
        .toLowerCase();
    final query = _filter.text.trim().toLowerCase();
    return [
      for (final option in widget.input.suggestions)
        if (option.value.length > 1 &&
            option.value.startsWith('@') &&
            _matchesSuggestion(option, typed) &&
            _matchesSuggestion(option, query))
          option,
    ];
  }

  bool _matchesSuggestion(PluginInputSuggestion option, String query) =>
      option.label.toLowerCase().contains(query) ||
      option.value.substring(1).toLowerCase().contains(query);

  bool _canInsert(TextEditingValue value, TextRange range, String option) =>
      !widget.busy &&
      widget.input.allowsEdit(_withSuggestion(value, range, option).text);

  bool _attachmentPanelOpen = false;

  Future<void> _pasteAttachment() async {
    final paste = widget.conversationAttachment?.onPaste;
    if (_pasting || widget.busy || paste == null) return;
    _pasting = true;
    final value = _controller.value;
    try {
      if (await paste() || !mounted) return;
      final target = _editorFocus.context;
      if (_editorFocus.hasFocus &&
          target != null &&
          target.mounted &&
          _controller.value == value) {
        Actions.maybeInvoke(
          target,
          const PasteTextIntent(SelectionChangedCause.keyboard),
        );
      }
    } finally {
      _pasting = false;
    }
  }

  KeyEventResult _suggestionKey(FocusNode node, KeyEvent event) {
    if (!_suggestions.isShowing ||
        event is! KeyDownEvent && event is! KeyRepeatEvent) {
      return KeyEventResult.ignored;
    }
    final keyboard = HardwareKeyboard.instance;
    if (keyboard.isAltPressed ||
        keyboard.isControlPressed ||
        keyboard.isMetaPressed ||
        keyboard.isShiftPressed ||
        !_filter.value.composing.isCollapsed) {
      return KeyEventResult.ignored;
    }
    final key = event.logicalKey;
    if (key == LogicalKeyboardKey.escape) {
      _dismissSuggestions();
      return KeyEventResult.handled;
    }
    final up = key == LogicalKeyboardKey.arrowUp;
    final down = key == LogicalKeyboardKey.arrowDown;
    final enter =
        key == LogicalKeyboardKey.enter ||
        key == LogicalKeyboardKey.numpadEnter;
    if (!up && !down && !enter) return KeyEventResult.ignored;
    final value = _controller.value;
    final trigger = _activeTrigger(value);
    if (trigger == null) return KeyEventResult.ignored;
    final options = _matchingSuggestions(value, trigger)
        .where((option) => _canInsert(value, trigger, option.value))
        .toList(growable: false);
    if (options.isEmpty) return KeyEventResult.handled;
    final current = options.indexWhere(
      (option) => option.value == _suggestionSelection.value,
    );
    if (enter) {
      _insertSuggestion(options[current < 0 ? 0 : current].value);
      return KeyEventResult.handled;
    }
    final index = current < 0
        ? (up ? options.length - 1 : 0)
        : (current + (up ? -1 : 1)).clamp(0, options.length - 1);
    final selected = options[index].value;
    _suggestionSelection.value = selected;
    if (_suggestionRows[selected]?.currentContext case final row?) {
      unawaited(
        Scrollable.ensureVisible(
          row,
          alignmentPolicy: up && current >= 0
              ? ScrollPositionAlignmentPolicy.keepVisibleAtStart
              : ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
        ),
      );
    }
    return KeyEventResult.handled;
  }

  Widget _suggestionList() => ListenableBuilder(
    listenable: Listenable.merge([_controller, _filter, _suggestionSelection]),
    builder: (context, _) {
      final value = _controller.value;
      final trigger = _activeTrigger(value);
      if (trigger == null || widget.input.suggestions.isEmpty) {
        return const SizedBox.shrink();
      }
      final options = _matchingSuggestions(value, trigger);
      final theme = Theme.of(context);
      final colors = theme.colorScheme;
      return Material(
        key: const ValueKey('plugin-suggestion-popup'),
        color: colors.surfaceContainerHigh,
        elevation: 5,
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(12),
          side: BorderSide(color: colors.outlineVariant),
        ),
        clipBehavior: Clip.antiAlias,
        child: Padding(
          padding: const EdgeInsets.all(6),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Focus(
                onKeyEvent: _suggestionKey,
                child: TextField(
                  key: const ValueKey('plugin-suggestion-search'),
                  controller: _filter,
                  groupId: _suggestions,
                  onChanged: (_) => _suggestionSelection.value = null,
                  inputFormatters: [LengthLimitingTextInputFormatter(64)],
                  decoration: InputDecoration(
                    hintText: widget.suggestionSearch,
                    isDense: true,
                    prefixIcon: const Icon(Icons.search, size: 18),
                    suffixIcon: IconButton(
                      tooltip: MaterialLocalizations.of(context)
                          .closeButtonTooltip,
                      onPressed: _dismissSuggestions,
                      icon: const Icon(Icons.close, size: 18),
                    ),
                  ),
                ),
              ),
              Flexible(
                child: options.isEmpty
                    ? SingleChildScrollView(
                        padding: const EdgeInsets.all(12),
                        child: Text(widget.suggestionEmpty),
                      )
                    : Scrollbar(
                        controller: _suggestionScroll,
                        thumbVisibility: true,
                        child: SingleChildScrollView(
                          controller: _suggestionScroll,
                          primary: false,
                          padding: const EdgeInsets.only(top: 4),
                          child: Column(
                            children: [
                              for (final option in options)
                                _suggestionRow(option, value, trigger, theme),
                            ],
                          ),
                        ),
                      ),
              ),
            ],
          ),
        ),
      );
    },
  );

  Widget _suggestionRow(
    PluginInputSuggestion suggestion,
    TextEditingValue value,
    TextRange range,
    ThemeData theme,
  ) {
    final (:label, value: option) = suggestion;
    final selected = _suggestionSelection.value == option;
    final enabled = _canInsert(value, range, option);
    final radius = BorderRadius.circular(8);
    return Semantics(
      key: _suggestionRows.putIfAbsent(option, GlobalKey.new),
      selected: selected,
      child: Ink(
        decoration: BoxDecoration(
          color: selected && enabled
              ? theme.colorScheme.secondaryContainer
              : null,
          borderRadius: radius,
        ),
        child: InkWell(
          key: ValueKey('plugin-suggestion-$option'),
          borderRadius: radius,
          onTap: enabled ? () => _insertSuggestion(option) : null,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
            child: Row(
              spacing: 10,
              children: [
                CircleAvatar(
                  radius: 15,
                  child: Text(
                    titleInitial(label),
                    style: theme.textTheme.labelMedium,
                  ),
                ),
                Expanded(child: OverflowLabel(label)),
              ],
            ),
          ),
        ),
      ),
    );
  }

  void _saveDraft() {
    final onEdit = widget.onEdit;
    if (onEdit == null) return;
    final value = _controller.value;
    if (value.composing.isCollapsed && value.text != _lastDraft) {
      _lastDraft = value.text;
      onEdit(value.text);
    }
  }

  @override
  void didUpdateWidget(PluginInputField oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.composerMenu != null && widget.composerMenu == null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !widget.busy && widget.composerMenu == null) {
          _composerActionFocus?.requestFocus();
        }
      });
    }
  }

  @override
  void dispose() {
    _suggestionSelection.dispose();
    _suggestionScroll.dispose();
    _filter.dispose();
    _editorFocus.dispose();
    _composerActionFocus?.dispose();
    _controller.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    final text = _controller.text;
    if (widget.busy ||
        !widget.input.accepts(text) ||
        !_controller.value.composing.isCollapsed) {
      return;
    }
    if (await widget.submit(text) &&
        mounted &&
        _controller.text == text &&
        _controller.value.composing.isCollapsed) {
      _controller.clear();
    }
  }

  @override
  Widget build(BuildContext context) {
    final conversation = widget.conversation;
    final wide = conversation && !widget.compact;
    final expandedCompose =
        widget.pageCompose &&
        widget.widePageCompose &&
        widget.availableHeight >= 400;
    final stackedCompose =
        expandedCompose ||
        (widget.composerAction != null && widget.availableHeight >= 320);
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final editorStyle = theme.textTheme.bodyLarge;
    final lineHeight =
        MediaQuery.textScalerOf(context).scale(editorStyle?.fontSize ?? 16) *
        (editorStyle?.height ?? 1.5);
    final composeMinLines = expandedCompose ? 2 : 1;
    final composeMaxLines = !widget.pageCompose || widget.availableHeight < 320
        ? 1
        : ((widget.availableHeight * 0.3 - 20) / lineHeight)
              .clamp(composeMinLines, expandedCompose ? 4 : 3)
              .floor();
    final defaultHeight = 2 * lineHeight + 12;
    // Reserve room for the toolbar, optional quote and a usable message viewport.
    final requestedLimit = math.min(
      widget.availableHeight * 0.45,
      widget.availableHeight - (widget.hasQuote ? 252 : 188),
    );
    final expansionLimit = math.max(
      0.0,
      math.min(
            requestedLimit,
            PresentationPreferences.maxConversationEditorHeight,
          ) -
          defaultHeight,
    );
    final expansion = (_draggedExpansion ?? widget.editorExpansion).clamp(
      0.0,
      expansionLimit,
    );
    final canResize =
        wide && widget.onResizeEditor != null && expansionLimit > 0;
    final radius = BorderRadius.circular(
      ClientAppearance.of(context)
              .controlsFor(theme.brightness)['inputs']
              .number('radius') ??
          12,
    );
    final compactConversation = conversation && !wide;
    final compactActionStyle = compactConversation
        ? IconButton.styleFrom(
            fixedSize: const Size.square(32),
            minimumSize: const Size.square(32),
            padding: EdgeInsets.zero,
            visualDensity: const VisualDensity(horizontal: -1, vertical: -1),
            tapTargetSize: MaterialTapTargetSize.padded,
          )
        : null;
    final compactBorder = OutlineInputBorder(
      borderRadius: BorderRadius.circular(14),
      borderSide: BorderSide.none,
    );
    final compactLines = widget.availableHeight < 320 ? 2 : 3;
    final field = TextField(
      key: const ValueKey('plugin-input'),
      groupId: _suggestions,
      controller: _controller,
      focusNode: _editorFocus,
      contextMenuBuilder: (_, editor) {
        if (widget.conversationAttachment?.onPaste == null) {
          return SystemContextMenu.isSupportedByField(editor)
              ? SystemContextMenu.editableText(editableTextState: editor)
              : AdaptiveTextSelectionToolbar.editableText(
                  editableTextState: editor,
                );
        }
        void paste() {
          editor.hideToolbar();
          unawaited(_pasteAttachment());
        }

        final buttons = editor.contextMenuButtonItems.toList();
        final index = buttons.indexWhere(
          (item) => item.type == ContextMenuButtonType.paste,
        );
        final item = ContextMenuButtonItem(
          type: ContextMenuButtonType.paste,
          onPressed: paste,
        );
        if (index < 0) {
          buttons.add(item);
        } else {
          buttons[index] = item;
        }
        return AdaptiveTextSelectionToolbar.buttonItems(
          anchors: editor.contextMenuAnchors,
          buttonItems: buttons,
        );
      },
      readOnly: widget.composerMenu != null,
      canRequestFocus: widget.composerMenu == null,
      onTap: _attachmentPanelOpen
          ? () => setState(() => _attachmentPanelOpen = false)
          : null,
      onTapOutside: (event) {
        if (_suggestions.isShowing) _suggestions.hide();
        if (event.kind == PointerDeviceKind.mouse) _editorFocus.unfocus();
      },
      minLines: widget.pageCompose
          ? composeMinLines
          : (compactConversation ? 1 : null),
      maxLines: wide
          ? null
          : (widget.pageCompose
                ? composeMaxLines
                : (compactConversation ? compactLines : 1)),
      expands: wide,
      textAlignVertical: wide ? TextAlignVertical.top : null,
      decoration: widget.pageCompose
          ? InputDecoration(
              hintText: widget.input.label,
              border: InputBorder.none,
              enabledBorder: InputBorder.none,
              focusedBorder: InputBorder.none,
              filled: false,
              isDense: true,
              contentPadding: EdgeInsets.symmetric(
                horizontal: expandedCompose ? 8 : 4,
                vertical: 10,
              ),
            )
          : !conversation
          ? InputDecoration(labelText: widget.input.label)
          : InputDecoration(
              hintText: widget.input.label,
              border: wide ? InputBorder.none : compactBorder,
              enabledBorder: wide ? InputBorder.none : compactBorder,
              focusedBorder: wide
                  ? InputBorder.none
                  : compactBorder.copyWith(
                      borderSide: BorderSide(
                        color: colors.primary.withValues(alpha: 0.55),
                      ),
                    ),
              filled: compactConversation,
              fillColor: colors.surfaceContainerLow,
              isDense: true,
              contentPadding: EdgeInsets.symmetric(
                horizontal: wide ? 1 : 8,
                vertical: wide ? 3 : 10,
              ),
            ),
      textInputAction: TextInputAction.send,
      inputFormatters: [_formatter],
      onEditingComplete: () {},
      onSubmitted: (_) => _submit(),
    );
    final send = ValueListenableBuilder(
      valueListenable: _controller,
      builder: (context, value, _) => IconButton.filledTonal(
        key: const ValueKey('plugin-submit'),
        style: compactActionStyle?.merge(
          IconButton.styleFrom(
            backgroundColor: colors.primary,
            foregroundColor: colors.onPrimary,
            disabledBackgroundColor: Colors.transparent,
            disabledForegroundColor: colors.onSurfaceVariant.withValues(
              alpha: 0.5,
            ),
          ),
        ),
        tooltip: widget.pageCompose || conversation
            ? widget.strings.sendPluginInput
            : widget.input.label,
        onPressed:
            widget.busy ||
                !value.composing.isCollapsed ||
                !widget.input.accepts(value.text)
            ? null
            : _submit,
        icon: Icon(
          widget.pageCompose || conversation
              ? Icons.arrow_upward_rounded
              : Icons.send_outlined,
          size: widget.compact ? 19 : 22,
        ),
      ),
    );
    final attachment = widget.conversationAttachment;
    Widget? sendOptions;
    Widget? attachmentPanel;
    if (attachment != null) {
      final entries = <AttachmentPanelAction>[
        if (attachment.onPressed case final choose?)
          (
            id: 'plugin-choose-image',
            icon: Icons.image_outlined,
            label: wide
                ? widget.strings.chooseImage
                : widget.strings.attachmentImages,
            run: choose,
          ),
        if (attachment.onFile case final choose?)
          (
            id: 'plugin-choose-file',
            icon: Icons.folder_open_outlined,
            label: wide
                ? widget.strings.chooseAttachmentFile
                : widget.strings.attachmentFiles,
            run: choose,
          ),
      ];
      final expanded = !wide && _attachmentPanelOpen && entries.isNotEmpty;
      Widget button(VoidCallback? onPressed) {
        final enabled = !widget.busy && entries.isNotEmpty ? onPressed : null;
        const key = ValueKey('plugin-send-attachment');
        final icon = Icon(Icons.add_rounded, size: wide ? 20 : 18);
        return wide
            ? IconButton.outlined(
                key: key,
                tooltip: attachment.label,
                onPressed: enabled,
                icon: icon,
              )
            : IconButton(
                key: key,
                style: compactActionStyle,
                tooltip: attachment.label,
                isSelected: expanded,
                onPressed: enabled,
                icon: icon,
                selectedIcon: Icon(
                  Icons.close_rounded,
                  size: 18,
                  color: colors.primary,
                ),
              );
      }

      if (wide) {
        sendOptions = MenuAnchor(
          style: attachmentMenuStyle(colors),
          builder: (_, controller, _) => button(
            () => controller.isOpen ? controller.close() : controller.open(),
          ),
          menuChildren: [
            for (final entry in entries)
              MenuItemButton(
                key: ValueKey(entry.id),
                onPressed: entry.run,
                leadingIcon: Icon(entry.icon, size: 18),
                child: Text(entry.label),
              ),
          ],
        );
      } else {
        sendOptions = button(() {
          if (!expanded) _editorFocus.unfocus();
          setState(() => _attachmentPanelOpen = !expanded);
        });
        if (expanded) {
          attachmentPanel = PluginAttachmentPanel(
            key: const ValueKey('plugin-attachment-panel'),
            actions: entries,
            enabled: !widget.busy,
            onSelected: (run) {
              setState(() => _attachmentPanelOpen = false);
              run();
            },
          );
        }
      }
    }
    final editor = conversation
        ? OverlayPortal.overlayChildLayoutBuilder(
            controller: _suggestions,
            overlayChildBuilder: _suggestionPopup,
            child: Focus(
              onKeyEvent: _suggestionKey,
              child: Shortcuts(
                shortcuts: {
                  if (!widget.busy && attachment?.onPaste != null)
                    SingleActivator(
                      LogicalKeyboardKey.keyV,
                      meta: theme.platform == TargetPlatform.macOS,
                      control: theme.platform != TargetPlatform.macOS,
                      includeRepeats: false,
                    ): const _PasteAttachmentIntent(),
                },
                child: Actions(
                  actions: {
                    _PasteAttachmentIntent:
                        CallbackAction<_PasteAttachmentIntent>(
                          onInvoke: (_) {
                            unawaited(_pasteAttachment());
                            return null;
                          },
                        ),
                  },
                  child: field,
                ),
              ),
            ),
          )
        : field;
    if (widget.pageCompose) {
      final attach = widget.onAttach == null
          ? null
          : IconButton.filledTonal(
              key: const ValueKey('plugin-compose-attach'),
              onPressed: widget.busy ? null : widget.onAttach,
              tooltip: widget.strings.excerptSelect,
              icon: const Icon(Icons.add_rounded, size: 20),
            );
      final action = widget.composerAction;
      final menu = widget.composerMenu;
      final actionControl = action == null
          ? null
          : _composerAction(action, menu, stackedCompose);
      final status = widget.composerStatus;
      final usage = status == null
          ? null
          : PluginComposerStatus(
              key: _composerStatusKey,
              label: status.label,
              progress: status.progress,
              showPercentage: expandedCompose,
              enabled: menu == null,
            );
      final composeEditor = KeyedSubtree(key: _composeEditorKey, child: editor);
      return DecoratedBox(
        decoration: BoxDecoration(
          border: Border.all(color: colors.outlineVariant),
          borderRadius: BorderRadius.circular(16),
          color: colors.surfaceContainerLow,
        ),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(12, 8, 8, 8),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (widget.excerpt case final attachment?)
                Row(
                  children: [
                    const Icon(Icons.attach_file, size: 16),
                    const SizedBox(width: 6),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          OverflowLabel(
                            '${attachment.name} · ${widget.strings.reviewLines(attachment.firstLine, attachment.lastLine)}',
                          ),
                          OverflowLabel(
                            '${widget.strings.excerptRecipient} ${attachment.recipient.profile.recipient}',
                            style: theme.textTheme.bodySmall,
                          ),
                        ],
                      ),
                    ),
                    IconButton(
                      onPressed: widget.busy ? null : widget.onRemove,
                      tooltip: widget.strings.excerptRemove,
                      icon: const Icon(Icons.close, size: 16),
                    ),
                  ],
                ),
              if (stackedCompose) ...[
                composeEditor,
                Row(
                  spacing: 6,
                  children: [
                    ?attach,
                    Expanded(
                      child: Align(
                        alignment: AlignmentDirectional.centerEnd,
                        child: Row(
                          mainAxisSize: MainAxisSize.min,
                          spacing: 6,
                          children: [
                            ?usage,
                            if (actionControl != null)
                              Flexible(child: actionControl),
                          ],
                        ),
                      ),
                    ),
                    send,
                  ],
                ),
              ] else
                Row(
                  spacing: 6,
                  children: [
                    ?attach,
                    Expanded(child: composeEditor),
                    ?usage,
                    ?actionControl,
                    send,
                  ],
                ),
            ],
          ),
        ),
      );
    }
    if (wide) {
      void resize(double value) {
        if (_savingExpansion) return;
        setState(() => _draggedExpansion = value.clamp(0.0, expansionLimit));
      }

      void adjust(double delta) {
        resize(expansion + delta);
        unawaited(_finishResize(true));
      }

      return DecoratedBox(
        decoration: BoxDecoration(
          color: colors.surfaceContainerLow,
          borderRadius: radius,
        ),
        child: Padding(
          padding: const EdgeInsetsDirectional.fromSTEB(12, 6, 8, 6),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (canResize)
                SizedBox(
                  height: 12,
                  child: Semantics(
                    label: widget.resizeLabel,
                    onIncrease: expansion < expansionLimit
                        ? () => adjust(24)
                        : null,
                    onDecrease: expansion > 0 ? () => adjust(-24) : null,
                    child: ResizeEdge(
                      key: const ValueKey('resize-conversation-editor'),
                      highlightKey: const ValueKey(
                        'conversation-editor-highlight',
                      ),
                      axis: Axis.vertical,
                      extent: expansion,
                      color: ClientAppearance.of(context).highlight(theme),
                      lineWidth: 3,
                      onResize: resize,
                      onEnd: _finishResize,
                      child: Container(
                        width: 32,
                        height: 3,
                        decoration: BoxDecoration(
                          color: colors.outlineVariant,
                          borderRadius: BorderRadius.circular(2),
                        ),
                      ),
                    ),
                  ),
                ),
              SizedBox(height: defaultHeight + expansion, child: editor),
              Row(spacing: 6, children: [?sendOptions, const Spacer(), send]),
            ],
          ),
        ),
      );
    }
    final row = Row(
      key: compactConversation
          ? const ValueKey('plugin-compact-composer')
          : null,
      spacing: compactConversation ? 0 : 6,
      crossAxisAlignment: compactConversation
          ? CrossAxisAlignment.end
          : CrossAxisAlignment.center,
      children: [
        ?sendOptions,
        Expanded(
          child: compactConversation
              ? ConstrainedBox(
                  constraints: const BoxConstraints(minHeight: 44),
                  child: editor,
                )
              : editor,
        ),
        send,
      ],
    );
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 6,
      children: [
        row,
        if (attachmentPanel != null)
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: 6,
              children: [
                Divider(
                  key: const ValueKey('plugin-attachment-divider'),
                  height: 1,
                  thickness: 1,
                  color: colors.outlineVariant,
                ),
                attachmentPanel,
              ],
            ),
          ),
      ],
    );
  }

  Widget _composerAction(
    ({String id, String label, VoidCallback onPressed}) action,
    OverlayChildLayoutBuilder? menu,
    bool showLabel,
  ) {
    final key = ValueKey('action-${action.id}');
    final onPressed = widget.busy ? null : action.onPressed;
    final focusNode = _composerActionFocus ??= FocusNode();
    final icon = Icon(
      menu == null ? Icons.expand_more_rounded : Icons.expand_less_rounded,
      size: 20,
    );
    final button = showLabel
        ? ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 360),
            child: TextButton(
              key: key,
              focusNode: focusNode,
              onPressed: onPressed,
              child: Row(
                mainAxisSize: MainAxisSize.min,
                spacing: 4,
                children: [
                  Flexible(child: OverflowLabel(action.label)),
                  icon,
                ],
              ),
            ),
          )
        : IconButton(
            key: key,
            focusNode: focusNode,
            tooltip: action.label,
            onPressed: onPressed,
            icon: icon,
          );
    return KeyedSubtree(
      key: _composerActionKey,
      child: menu == null ? button : _ComposerMenuAnchor(menu, button),
    );
  }
}

class _PasteAttachmentIntent extends Intent {
  const _PasteAttachmentIntent();
}

class _ComposerMenuAnchor extends StatefulWidget {
  const _ComposerMenuAnchor(this.builder, this.child);

  final OverlayChildLayoutBuilder builder;
  final Widget child;

  @override
  State<_ComposerMenuAnchor> createState() => _ComposerMenuAnchorState();
}

class _ComposerMenuAnchorState extends State<_ComposerMenuAnchor> {
  final _menu = OverlayPortalController()..show();

  @override
  Widget build(BuildContext context) => OverlayPortal.overlayChildLayoutBuilder(
    controller: _menu,
    overlayChildBuilder: widget.builder,
    child: widget.child,
  );
}
