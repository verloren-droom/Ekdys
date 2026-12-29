import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:material_ui/material_ui.dart';
import 'package:flutter/foundation.dart' show listEquals;

import '../../attachment_metadata.dart';
import '../../cli_error.dart';
import '../../diagnostics.dart';
import '../../bridge/client_bridge.dart';
import '../../bridge/https_request.dart';
import '../../bridge/plugin_attachments.dart';
import '../../bridge/plugin_view.dart';
import '../../local_attachment.dart';
import '../../local_image.dart';
import '../../local_media.dart';
import '../../platform/attachment_export.dart';
import '../../platform/attachment_picker.dart';
import '../../platform/selected_file.dart' show SelectionFailure;
import '../../presentation_preferences.dart';
import '../../strings.dart';
import '../../theme/theme.dart';
import '../client_notice.dart';
import '../file_drop_target.dart';
import '../overflow_label.dart';
import '../resize_edge.dart';
import '../review/document_review.dart';
import '../review/excerpt_picker.dart';
import '../review/review_page.dart';
import '../review/text_patch.dart';
import 'conversation_message.dart';
import 'conversation_viewport.dart';
import 'attachment_transfer_progress.dart';
import 'plugin_action_icon.dart';
import 'plugin_avatar.dart';
import 'plugin_dialog.dart';
import 'plugin_input_field.dart';
import 'plugin_attachment_confirmation.dart';
import 'plugin_image_viewer.dart';
import 'plugin_page_menu.dart';
import 'plugin_pages.dart';
import 'plugin_page_panel.dart';
import 'plugin_resource_player.dart';

typedef _Conversation = ({
  ClientBridge bridge,
  int generation,
  String? navigation,
  String? selected,
  String? input,
});
typedef _AttachmentSelection = ({_Conversation owner, PluginListItem item});

/// Validity changes immediately, even while Flutter is removing the workspace.
/// Dialogs and previews on other routes may rebuild once that frame unwinds.
final class _AttachmentOffer extends ChangeNotifier {
  _AttachmentOffer(this._owner, this._matches) {
    _owner.addListener(_check);
  }

  final Listenable _owner;
  bool Function()? _matches;

  bool current() => _matches?.call() ?? false;

  void _check() {
    if (!current()) retire();
  }

  void retire() {
    if (_matches == null) return;
    _matches = null;
    _owner.removeListener(_check);
    if (!hasListeners) return;
    scheduleMicrotask(() {
      if (hasListeners) notifyListeners();
    });
  }

  @override
  void dispose() {
    retire();
    super.dispose();
  }
}

typedef _ExpandedAttachment = ({
  _AttachmentSelection selection,
  ConversationAttachmentPreview content,
  AttachmentContent source,
});
typedef _QuoteDraft = ({
  _Conversation conversation,
  PluginListItem source,
  PluginQuoteSelection selection,
  String preview,
});

/// Accepted plugin view only. Host controls remain outside its content surface.
class PluginWorkspace extends StatefulWidget {
  const PluginWorkspace({
    super.key,
    required this.bridge,
    required this.strings,
    this.serverWorkspace = false,
    this.setupLabel,
    this.emptyDetail,
    this.onSetup,
    this.conversationListWidth,
    this.onResizeConversationList,
    this.editorExpansion = 0,
    this.onResizeEditor,
  });
  final ClientBridge bridge;
  final ClientStrings strings;
  final bool serverWorkspace;
  final String? setupLabel;
  final String? emptyDetail;
  final VoidCallback? onSetup;
  final double? conversationListWidth;
  final Future<void> Function(double)? onResizeConversationList;
  final double editorExpansion;
  final Future<void> Function(double)? onResizeEditor;

  @override
  State<PluginWorkspace> createState() => _PluginWorkspaceState();
}

class _PluginWorkspaceState extends State<PluginWorkspace>
    with WidgetsBindingObserver {
  ClientBridge get bridge => widget.bridge;
  AttachmentClipboard? _clipboard;
  bool _clipboardChecked = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  Future<void> _checkClipboard() async {
    _clipboardChecked = true;
    final clipboard = await AttachmentClipboard.detect();
    if (mounted && clipboard != null) setState(() => _clipboard = clipboard);
  }

  @override
  void didUpdateWidget(PluginWorkspace oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(bridge, oldWidget.bridge)) _attachmentOffer?.retire();
  }

  (ClientBridge, int, String)? _opened;
  ((ClientBridge, int, String), String)? _search;
  double? _draggedListWidth;
  _QuoteDraft? _quoteDraft;
  (ClientBridge, int)? _draftOwner;
  static const _maxMessageDrafts = 12;
  final _messageDrafts = <(String, String?, String), String>{};
  final _workspaceClosed = ValueNotifier(false);
  (_Conversation, String)? _highlight;
  Timer? _highlightTimer;
  var _viewport = ConversationViewport();
  Object? _locating;
  PluginView? _backgroundView;
  (PluginView, String)? _pendingInput;
  (int, String?, PluginConnectionIssue?)? _reportedError;

  ({String input, LocalExcerpt value})? _excerptDraft;
  bool _choosingExcerpt = false;
  _AttachmentOffer? _attachmentOffer;
  bool get _choosingAttachment => _attachmentOffer != null;
  ({
    _Conversation owner,
    List<AttachmentCandidate> files,
    AttachmentTransferControl control,
  })?
  _upload;
  ({_AttachmentSelection selection, AttachmentTransferControl control})?
  _download;
  final _viewerTransfer = ValueNotifier<AttachmentTransferControl?>(null);
  final _collapsedAttachments = <String>{};
  final _checkedCachedAttachments = <String, String?>{};
  _Conversation? _attachmentOwner;
  bool _savingAttachment = false;
  bool _copyingAttachment = false;
  bool _cachePaused = false;
  final _expandedAttachments = <String, _ExpandedAttachment>{};
  String? _activeAttachmentPlayer;
  ({_AttachmentSelection selection, Object token})? _openingAttachment;

  Future<bool> _offerAttachments(
    PluginView observed,
    Future<List<LocalAttachment>> Function(bool Function() current) acquire,
  ) async {
    if (!mounted) return true;
    final bridge = widget.bridge;
    final attachments = observed.attachments;
    final owner = _conversation(observed);
    final recipient = observed.navigation?.items
        .where((entry) => entry.id == owner.selected)
        .firstOrNull
        ?.label;
    if (attachments == null ||
        recipient == null ||
        _choosingAttachment ||
        bridge.attachmentInProgress ||
        bridge.busy ||
        bridge.status != BridgeStatus.active ||
        !identical(bridge.view, observed)) {
      return true;
    }
    // Observe every change. A recipient or policy can change and change back
    // between frames while a native picker or a paused upload is outstanding.
    final offer = _AttachmentOffer(bridge, () {
      final view = bridge.view;
      final policy = view?.attachments;
      return mounted &&
          bridge.status == BridgeStatus.active &&
          view != null &&
          _conversation(view) == owner &&
          policy != null &&
          policy.send == attachments.send &&
          policy.pageTransfer == attachments.pageTransfer &&
          policy.read == attachments.read &&
          policy.maxBytes == attachments.maxBytes &&
          policy.maxCount == attachments.maxCount &&
          listEquals(policy.formats, attachments.formats);
    });
    final current = offer.current;
    setState(() => _attachmentOffer = offer);
    var sources = <LocalAttachment>[];
    final candidates = <AttachmentCandidate>[];
    Future<void> closeCandidates() async {
      final closing = <Future<void>>[];
      for (final file in candidates) {
        file.thumbnail?.dispose();
        if (file.content case final content?) closing.add(content.close());
      }
      candidates.clear();
      await Future.wait(closing);
    }

    Future<void>? releasing;
    Future<void> releaseCandidates() => releasing ??= closeCandidates();

    try {
      sources = await acquire(current);
      if (sources.isEmpty) return !current();
      if (sources.length > attachments.maxCount) {
        throw const FormatException('attachment_count_exceeded');
      }
      for (final source in sources) {
        if (!current()) return true;
        try {
          candidates.add(
            await _prepareAttachment(source, attachments, current),
          );
        } finally {
          await source.clear();
        }
      }
      if (!mounted || !current()) return true;
      if (candidates.isEmpty) return true;
      final strings = widget.strings;
      final confirmed = await showDialog<List<AttachmentCandidate>>(
        context: context,
        builder: (_) => PluginAttachmentConfirmation(
          files: candidates,
          recipient: recipient,
          strings: strings,
          owner: offer,
          current: current,
          onInvalidated: () => releaseCandidates().ignore(),
        ),
      );
      if (confirmed == null || !current()) return true;
      final control = AttachmentTransferControl();
      offer.addListener(control.cancel);
      setState(
        () => _upload = (owner: owner, files: confirmed, control: control),
      );
      bool accepted;
      try {
        accepted = await bridge.sendAttachments(
          bridge.view!,
          [
            for (final file in confirmed)
              if (file.content case final content?)
                (content: content, name: file.name),
          ],
          current: current,
          control: control,
        );
      } finally {
        offer.removeListener(control.cancel);
        if (mounted && _upload?.control == control) {
          setState(() => _upload = null);
        }
        control.dispose();
      }
      if (!accepted && current()) {
        _attachmentError(
          bridge.error == 'file_transfer_too_large'
              ? widget.strings.serverFileTooLarge
              : null,
        );
      }
      return true;
    } catch (error) {
      if (error == SelectionFailure.cancelled) return true;
      final code = error is FormatException ? error.message : null;
      if (current()) {
        _attachmentError(switch (code) {
          'attachment_format_disabled' =>
            widget.strings.attachmentFormatDisabled,
          'attachment_count_exceeded' => widget.strings.attachmentCountLimit(
            attachments.maxCount,
          ),
          'attachment_file_size' when attachments.maxBytes != null =>
            widget.strings.attachmentSizeLimit(
              widget.strings.storageSize(attachments.maxBytes!),
            ),
          _ => null,
        });
      }
      return true;
    } finally {
      offer.dispose();
      try {
        await Future.wait([
          for (final source in sources) source.clear(),
          releaseCandidates(),
        ]);
      } finally {
        if (mounted) setState(() => _attachmentOffer = null);
      }
    }
  }

  Future<AttachmentCandidate> _prepareAttachment(
    LocalAttachment source,
    PluginAttachments policy,
    bool Function() current,
  ) async {
    final name = source.name;
    final strings = widget.strings;
    final label = name ?? strings.pluginImage;
    final imageFormat = attachmentImageFormat(name);
    String? error;
    try {
      if (policy.maxBytes != null && source.size > policy.maxBytes!) {
        error = strings.attachmentSizeLimit(
          strings.storageSize(policy.maxBytes!),
        );
      } else if (!policy.formats.contains(
        imageFormat?.name ?? attachmentExtension(name!),
      )) {
        error = strings.attachmentFormatDisabled;
      } else if (validAttachmentLength(source.size)) {
        if (name != null) checkedAttachmentName(name);
        ui.Image? thumbnail;
        LocalMedia? media;
        if (source.content case final selected?) {
          if (imageFormat == null) {
            if (localMediaFormat(name!) case final format?) {
              media = await bridge.inspectAttachment(
                selected,
                format,
                upload: true,
                current: current,
              );
            } else {
              await validateAttachmentFile(name, selected);
            }
          } else if (source.size <= maxLocalImageBytes) {
            thumbnail = await selected.withBytes(
              (bytes) =>
                  tryAttachmentImagePreview(bytes, imageFormat, side: 96),
            );
          } else {
            final signature = await selected.readAt(
              0,
              imageFormat.signature.length,
            );
            try {
              if (!imageFormat.matches(signature)) {
                throw const FormatException();
              }
            } finally {
              signature.fillRange(0, signature.length, 0);
            }
          }
        }
        final content = source.takeContent();
        if (content != null) {
          return (
            label: label,
            name: name,
            size: source.size,
            content: content,
            thumbnail: thumbnail,
            media: media,
            error: null,
          );
        }
      }
    } on CliOperationError catch (failure, stack) {
      if (failure.code == 'media_unsupported') {
        error = strings.attachmentPreviewUnsupported;
      } else if (current() && failure.code != 'gui_request_cancelled') {
        reportFailure(failure.code, stack);
      }
    } on FormatException {
      // Invalid files remain visible in the batch.
    } on Exception catch (_, stack) {
      if (current()) reportFailure('attachment_read_failed', stack);
    }
    return (
      label: label,
      name: name,
      size: source.size,
      content: null,
      thumbnail: null,
      media: null,
      error: error ?? strings.attachmentUnavailable,
    );
  }

  PluginListItem? _currentAttachment(
    _Conversation owner,
    PluginListItem expected,
  ) {
    final view = bridge.view;
    if (!mounted ||
        view == null ||
        view.attachments == null ||
        bridge.status != BridgeStatus.active ||
        _conversation(view) != owner) {
      return null;
    }
    return view.items
        .where(
          (item) =>
              item.id == expected.id &&
              item.attachmentBytes == expected.attachmentBytes &&
              item.attachmentName == expected.attachmentName &&
              item.attachmentSha256 == expected.attachmentSha256,
        )
        .firstOrNull;
  }

  void _collapseAttachment(String id) {
    final preview = _expandedAttachments.remove(id);
    if (_activeAttachmentPlayer == id) _activeAttachmentPlayer = null;
    preview?.content.image?.dispose();
    unawaited(preview?.source.close());
  }

  void _rememberAttachment(
    _AttachmentSelection selection,
    ConversationAttachmentPreview content,
    AttachmentContent source,
  ) {
    final id = selection.item.id;
    setState(() {
      if (_expandedAttachments.containsKey(id)) _collapseAttachment(id);
      if (content.media != null) {
        final previous = _activeAttachmentPlayer;
        if (previous != null) _collapseAttachment(previous);
        _activeAttachmentPlayer = id;
      }
      _expandedAttachments[id] = (
        selection: selection,
        content: content,
        source: source,
      );
    });
  }

  Future<bool> _expandAttachment(
    PluginView observed,
    PluginListItem item, {
    bool cacheOnly = false,
    Future<void> Function(Uint8List bytes)? prepareViewer,
  }) async {
    if (bridge.busy ||
        bridge.attachmentInProgress ||
        _openingAttachment != null ||
        !identical(bridge.view, observed)) {
      return false;
    }
    final owner = _conversation(observed);
    final selection = (owner: owner, item: item);
    final request = (selection: selection, token: Object());
    bool current() =>
        mounted &&
        (!cacheOnly || _checkedCachedAttachments.containsKey(item.id)) &&
        _openingAttachment == request &&
        _currentAttachment(owner, item) != null;
    setState(() => _openingAttachment = request);
    AttachmentContent? source;
    try {
      source = await _readCurrentAttachment(
        selection,
        current,
        cacheOnly: cacheOnly,
      );
      if (!current()) return false;
      if (source == null) {
        if (!cacheOnly) _attachmentError();
        return false;
      }
      final content = await _attachmentPreview(
        item,
        source,
        prepareViewer,
        current,
      );
      if (!current()) {
        content.image?.dispose();
        return false;
      }
      _rememberAttachment(selection, content, source);
      source = null;
      return true;
    } on Exception {
      if (current() && !cacheOnly) _attachmentError();
      return false;
    } finally {
      await source?.close();
      if (mounted && _openingAttachment == request) {
        setState(() => _openingAttachment = null);
      }
    }
  }

  Future<ConversationAttachmentPreview> _attachmentPreview(
    PluginListItem item,
    AttachmentContent source,
    Future<void> Function(Uint8List bytes)? prepareViewer,
    bool Function() current,
  ) async {
    final name = item.attachmentName;
    const unavailable = (image: null, text: null, media: null);
    if (attachmentImageFormat(name) case final format?) {
      if (source.size > maxLocalImageBytes) return unavailable;
      final side = _thumbnailSide;
      return source.withBytes((bytes) async {
        if (prepareViewer != null) await prepareViewer(bytes);
        final image = await tryAttachmentImagePreview(
          bytes,
          format,
          side: side,
        );
        return (image: image, text: null, media: null);
      });
    }
    if (name == null || !supportsFileAttachmentPreview(name)) {
      return unavailable;
    }
    try {
      if (localMediaFormat(name) case final format?) {
        final media = await bridge.inspectAttachment(
          source,
          format,
          upload: false,
          current: current,
        );
        return (image: null, text: null, media: media);
      }
      final text = await attachmentTextPreview(source);
      return (image: null, text: text, media: null);
    } on CliOperationError catch (failure, stack) {
      if (current() &&
          failure.code != 'media_unsupported' &&
          failure.code != 'gui_request_cancelled') {
        reportFailure(failure.code, stack);
      }
      return unavailable;
    } on FormatException {
      return unavailable;
    }
  }

  int get _thumbnailSide =>
      (inlineImageBounds.longestSide * View.of(context).devicePixelRatio)
          .ceil();

  @override
  void didHaveMemoryPressure() {
    _cachePaused = true;
    _checkedCachedAttachments.clear();
    _trimPreviews(const {}, keepPlayer: true);
  }

  void _trimPreviews(
    Map<String, PluginListItem> visible, {
    bool keepPlayer = false,
  }) {
    if (_savingAttachment || _copyingAttachment) return;
    final expired = _expandedAttachments.keys
        .where(
          (id) =>
              !(keepPlayer && id == _activeAttachmentPlayer) &&
              !visible.containsKey(id),
        )
        .toList();
    if (expired.isEmpty) return;
    setState(() {
      for (final id in expired) {
        _collapseAttachment(id);
        _checkedCachedAttachments.remove(id);
      }
    });
  }

  bool _onScroll(ScrollNotification event) {
    if (event.depth != 0) return false;
    if (event is ScrollStartNotification) {
      // The pending restore belongs to the old viewport, even if scrolling
      // ends before its I/O completes. Let the next idle frame reselect it.
      _checkedCachedAttachments.remove(_openingAttachment?.selection.item.id);
    }
    if (event is ScrollStartNotification && event.dragDetails != null ||
        event is ScrollUpdateNotification && event.dragDetails != null) {
      _locating = null;
    }
    if (event is ScrollEndNotification) {
      final view = bridge.view;
      if (view != null) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!mounted || !identical(bridge.view, view)) return;
          _cachePaused = false;
          _refreshPreviews(view);
        });
      }
    }
    return false;
  }

  // Cached media still requires explicit user intent to open a decoder.
  bool _canRestorePreview(String? name) =>
      attachmentImageFormat(name) != null ||
      (name != null &&
          localMediaFormat(name) == null &&
          supportsFileAttachmentPreview(name));

  void _refreshPreviews(PluginView view) {
    if (!mounted || !identical(bridge.view, view)) return;
    if (!view.conversation || _locating != null || _viewport.scrolling) return;
    final visible = {
      for (final item in _viewport.retainedAttachments(
        view.items,
        player: _activeAttachmentPlayer,
      ))
        item.id: item,
    };
    _checkedCachedAttachments.removeWhere(
      (id, digest) =>
          !visible.containsKey(id) || visible[id]?.attachmentSha256 != digest,
    );
    _trimPreviews(visible);
    if (_cachePaused ||
        bridge.busy ||
        bridge.attachmentInProgress ||
        _download != null ||
        _openingAttachment != null) {
      return;
    }
    final item = visible.values
        .where(
          (item) =>
              !_expandedAttachments.containsKey(item.id) &&
              !_collapsedAttachments.contains(item.id) &&
              !_checkedCachedAttachments.containsKey(item.id) &&
              _canRestorePreview(item.attachmentName) &&
              bridge.hasCachedAttachment(view, item),
        )
        .firstOrNull;
    if (item == null) return;
    _checkedCachedAttachments[item.id] = item.attachmentSha256;
    unawaited(_expandAttachment(view, item, cacheOnly: true));
  }

  Future<void> _copyAttachment(PluginView observed, PluginListItem item) async {
    final clipboard = _clipboard;
    if (clipboard == null ||
        !clipboard.canCopy(item.attachmentBytes ?? 0) ||
        _copyingAttachment ||
        bridge.busy ||
        !identical(bridge.view, observed)) {
      return;
    }
    final owner = _conversation(observed);
    bool current() => _currentAttachment(owner, item) != null;
    setState(() => _copyingAttachment = true);
    try {
      final content = await _readCurrentAttachment((
        owner: owner,
        item: item,
      ), current);
      if (content == null) return;
      final bool copied;
      try {
        if (!current()) return;
        copied = await content.withBytes(
          (bytes) async =>
              current() && await clipboard.copy(item.attachmentName, bytes),
        );
      } finally {
        await content.close();
      }
      if (!mounted || !current()) return;
      if (copied) {
        showClientSuccess(context, widget.strings.attachmentCopied);
      } else {
        _attachmentError(widget.strings.attachmentCopyFailed);
      }
    } catch (_) {
      if (current()) _attachmentError(widget.strings.attachmentCopyFailed);
    } finally {
      if (mounted) setState(() => _copyingAttachment = false);
    }
  }

  Future<void> _saveAttachment(PluginView observed, PluginListItem item) async {
    if (_savingAttachment || bridge.busy || !identical(bridge.view, observed)) {
      return;
    }
    final owner = _conversation(observed);
    bool current() => _currentAttachment(owner, item) != null;
    setState(() => _savingAttachment = true);
    try {
      await _exportAttachment((owner: owner, item: item), current);
    } catch (_) {
      if (current()) _attachmentError(widget.strings.attachmentSaveFailed);
    } finally {
      if (mounted) setState(() => _savingAttachment = false);
    }
  }

  Future<AttachmentContent?> _readCurrentAttachment(
    _AttachmentSelection selection,
    bool Function() current, {
    bool cacheOnly = false,
  }) async {
    final view = bridge.view;
    final item = _currentAttachment(selection.owner, selection.item);
    if (view == null || item == null || !current() || _download != null) {
      return null;
    }
    final preview = _expandedAttachments[item.id];
    if (preview != null) {
      bool displayed() =>
          current() &&
          identical(_expandedAttachments[item.id]?.source, preview.source) &&
          _currentAttachment(preview.selection.owner, preview.selection.item) !=
              null;
      if (!displayed() || bridge.busy || bridge.attachmentInProgress) {
        return null;
      }
      AttachmentContent? result;
      try {
        result = await bridge.readAttachment(
          view,
          item,
          current: displayed,
          preview: preview.source,
        );
        return result;
      } finally {
        if (result == null && displayed()) {
          setState(() {
            _collapsedAttachments.add(item.id);
            _collapseAttachment(item.id);
          });
        }
      }
    }
    if (cacheOnly) {
      return bridge.readAttachment(
        view,
        item,
        current: current,
        cacheOnly: true,
      );
    }
    final control = AttachmentTransferControl();
    setState(() => _download = (selection: selection, control: control));
    _viewerTransfer.value = control;
    try {
      return await bridge.readAttachment(
        view,
        item,
        current: current,
        control: control,
      );
    } finally {
      if (mounted && _download?.control == control) {
        setState(() => _download = null);
        _viewerTransfer.value = null;
      }
      control.dispose();
    }
  }

  Future<void> _exportAttachment(
    _AttachmentSelection selection,
    bool Function() current,
  ) => saveAttachmentAs(
    selection.item.attachmentName ?? 'image.png',
    current: current,
    read: () => _readCurrentAttachment(selection, current),
  );

  PluginViewerImage _viewerImage(
    _AttachmentSelection selection,
    LocalImageFormat format, {
    ui.Image? Function()? takePrepared,
  }) => (
    name: selection.item.attachmentName,
    bytes: selection.item.attachmentBytes!,
    current: () => _currentAttachment(selection.owner, selection.item) != null,
    load: (current) async {
      if (current()) {
        final image = takePrepared?.call();
        if (image != null) return image;
      }
      final content = await _readCurrentAttachment(selection, current);
      if (content == null) return null;
      try {
        if (!current()) return null;
        if (content.size > maxLocalImageBytes) return null;
        return await content.withBytes<ui.Image?>((bytes) async {
          final image = await decodeAttachmentImage(bytes, format);
          if (!current()) {
            image.dispose();
            return null;
          }
          if (!_expandedAttachments.containsKey(selection.item.id)) {
            try {
              final inline = await decodeAttachmentImage(
                bytes,
                format,
                side: _thumbnailSide,
              );
              if (!current()) {
                inline.dispose();
                image.dispose();
                return null;
              }
              _rememberAttachment(selection, (
                image: inline,
                text: null,
                media: null,
              ), content.share());
            } on Exception {
              image.dispose();
              rethrow;
            }
          }
          return image;
        });
      } finally {
        await content.close();
      }
    },
    save: (current) => _exportAttachment(selection, current),
  );

  Future<void> _openImages(PluginView observed, PluginListItem item) async {
    if (bridge.busy ||
        bridge.attachmentInProgress ||
        !identical(bridge.view, observed) ||
        ModalRoute.of(context)?.isCurrent != true) {
      return;
    }
    final owner = _conversation(observed);
    final format = attachmentImageFormat(item.attachmentName);
    if (format == null) return;
    ui.Image? prepared;
    ui.Image? takePrepared() {
      final image = prepared;
      prepared = null;
      return image;
    }

    try {
      if (_expandedAttachments[item.id]?.content.image == null) {
        final expanded = await _expandAttachment(
          observed,
          item,
          prepareViewer: (bytes) async {
            prepared = await tryAttachmentImagePreview(bytes, format);
          },
        );
        if (!expanded || !mounted || prepared == null) return;
        final current = _currentAttachment(owner, item);
        if (current == null || ModalRoute.of(context)?.isCurrent != true) {
          return;
        }
        item = current;
        observed = bridge.view!;
      }
      final candidates = [
        for (final entry in observed.items)
          if (entry.attachmentBytes != null)
            if (attachmentImageFormat(entry.attachmentName) case final format?)
              (item: entry, format: format),
      ];
      final index = candidates.indexWhere(
        (entry) => identical(entry.item, item),
      );
      if (index < 0) return;
      await showPluginImageViewer(
        context,
        strings: widget.strings,
        owner: bridge,
        transfer: _viewerTransfer,
        images: [
          for (final entry in candidates)
            _viewerImage(
              (owner: owner, item: entry.item),
              entry.format,
              takePrepared: identical(entry.item, item) ? takePrepared : null,
            ),
        ],
        initialIndex: index,
      );
    } finally {
      prepared?.dispose();
      if (_download?.selection.owner == owner) _download?.control.cancel();
    }
  }

  void _attachmentError([String? message]) {
    final colors = Theme.of(context).colorScheme;
    ScaffoldMessenger.maybeOf(context)?.showSnackBar(
      SnackBar(
        backgroundColor: colors.errorContainer,
        content: Text(
          bridge.error == 'file_transfer_too_large'
              ? widget.strings.serverFileTooLarge
              : message ?? widget.strings.attachmentUnavailable,
          style: TextStyle(color: colors.onErrorContainer),
        ),
      ),
    );
  }

  Future<void> _attach(
    PluginView view,
    String input,
    ExcerptDestination recipient,
  ) async {
    if (_choosingExcerpt) return;
    final owner = (bridge, bridge.widgetGeneration);
    final previous = _excerptDraft;
    bool current() =>
        mounted &&
        !_workspaceClosed.value &&
        (bridge, bridge.widgetGeneration) == owner &&
        bridge.status == BridgeStatus.active &&
        !bridge.busy &&
        identical(view, bridge.view) &&
        _excerptDraft == previous &&
        identical(bridge.excerptRecipient, recipient);
    if (!current()) return;
    setState(() => _choosingExcerpt = true);
    try {
      final result = await chooseExcerpt(
        context,
        widget.strings,
        recipient,
        Listenable.merge([bridge, _workspaceClosed]),
        current,
      );
      if (result != null && current()) {
        setState(() => _excerptDraft = (input: input, value: result));
      }
    } on Exception {
      if (mounted && current()) {
        await showClientError(
          context,
          widget.strings,
          widget.strings.reviewError('format'),
        );
      }
    } finally {
      if (mounted) setState(() => _choosingExcerpt = false);
    }
  }

  DocumentReview? _review;
  bool _reviewOpen = false;

  Future<void> _openReview(String source, TextPatch patch) async {
    final owner = (bridge, bridge.widgetGeneration);
    bool active() =>
        mounted &&
        bridge.status == BridgeStatus.active &&
        (bridge, bridge.widgetGeneration) == owner;
    final strings = widget.strings;
    if (_review?.source != source) {
      final review = _review;
      if (review != null && review.applied.isNotEmpty && !review.copySaved) {
        final approved = await showDialog<bool>(
          context: context,
          builder: (context) => AlertDialog(
            title: Text(strings.reviewReplace),
            content: Text(
              review.savesCopy
                  ? strings.reviewDiscardCopy
                  : strings.reviewReplaceDetail,
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context, false),
                child: Text(strings.cancel),
              ),
              FilledButton(
                onPressed: () => Navigator.pop(context, true),
                child: Text(strings.continueAction),
              ),
            ],
          ),
        );
        if (approved != true || !mounted || !active()) return;
      }
      _review?.retire();
      _review = DocumentReview(source, patch);
    }
    setState(() => _reviewOpen = true);
  }

  void _back() => setState(() {
    _attachmentOffer?.retire();
    _opened = null;
    _locating = null;
    _clearExpandedAttachments();
    _openingAttachment = null;
    _download?.control.cancel();
  });

  _Conversation _conversation(PluginView view) => (
    bridge: bridge,
    generation: bridge.widgetGeneration,
    navigation: view.navigation?.id,
    selected: view.navigation?.selected,
    input: view.input?.id,
  );

  String _messageAuthor(PluginListItem item, Map<String, String>? labels) =>
      labels?['item.${item.id}.sender'] ??
      item.sender ??
      (item.side == PluginMessageSide.outgoing
          ? widget.strings.conversationYou
          : widget.strings.conversationUnknownSender);

  ValueChanged<PluginQuoteRange?>? _quoteAction(
    PluginView view,
    PluginListItem item,
  ) {
    final text = item.text;
    if (text == null || !item.canQuote || view.input == null) return null;
    return (range) {
      if (!mounted ||
          !identical(bridge.view, view) ||
          bridge.status != BridgeStatus.active ||
          bridge.busy ||
          (range != null && item.attachmentBytes != null)) {
        return;
      }
      final preview = range == null
          ? text
          : String.fromCharCodes(
              text.runes.skip(range.start).take(range.end - range.start),
            );
      setState(
        () => _quoteDraft = (
          conversation: _conversation(view),
          source: item,
          selection: PluginQuoteSelection(item.id, range: range),
          preview: preview,
        ),
      );
    };
  }

  Future<void> _openQuote(PluginView view, PluginListItem item) async {
    final owner = _conversation(view);
    final token = Object();
    _locating = token;
    try {
      if (!await bridge.actOnItem(view, item, followQuote: true) || !mounted) {
        return;
      }
      await WidgetsBinding.instance.endOfFrame;
      final loaded = bridge.view;
      if (mounted &&
          _locating == token &&
          loaded != null &&
          _conversation(loaded) == owner) {
        await _locateMessage(loaded, item.quote!.id);
      }
    } finally {
      _finishLocating(token);
    }
  }

  void _finishLocating(Object token) {
    if (!mounted || _locating != token) return;
    _locating = null;
    final view = bridge.view;
    if (view != null) _refreshPreviews(view);
  }

  Future<void> _locateMessage(PluginView view, String id) async {
    if (!identical(bridge.view, view)) return;
    final index = view.items.indexWhere((item) => item.id == id);
    if (index < 0) return;
    final token = Object();
    _locating = token;
    bool current() =>
        mounted && _locating == token && identical(bridge.view, view);
    try {
      if (!await _viewport.reveal(view.items.length - 1 - index, current) ||
          !current()) {
        return;
      }
      setState(() => _highlight = (_conversation(view), id));
      _highlightTimer?.cancel();
      _highlightTimer = Timer(const Duration(milliseconds: 1050), () {
        setState(() => _highlight = null);
      });
    } finally {
      _finishLocating(token);
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _workspaceClosed.value = true;
    _workspaceClosed.dispose();
    _attachmentOffer?.retire();
    _download?.control.cancel();
    _viewerTransfer.dispose();
    _highlightTimer?.cancel();
    _clearExpandedAttachments();
    _review?.retire();
    super.dispose();
  }

  void _clearExpandedAttachments() {
    while (_expandedAttachments.isNotEmpty) {
      _collapseAttachment(_expandedAttachments.keys.first);
    }
  }

  ContextMenuButtonItem? _itemMenuAction(
    PluginView view,
    PluginListItem item, {
    VoidCallback? onSelected,
  }) {
    final action = item.menuAction;
    if (action == null) return null;
    final labels = view.localized(widget.strings.localeTag)?.labels;
    return ContextMenuButtonItem(
      label: labels?['action.${action.id}'] ?? action.label,
      onPressed: () {
        onSelected?.call();
        bridge.actOnItem(view, item);
      },
    );
  }

  void _showMessage(PluginView view, PluginListItem item) {
    final text = item.text;
    if (text == null ||
        !identical(bridge.view, view) ||
        bridge.status != BridgeStatus.active) {
      return;
    }
    final strings = widget.strings;
    final quote = _quoteAction(view, item);
    showDialog<void>(
      context: context,
      builder: (context) => ListenableBuilder(
        listenable: bridge,
        builder: (context, _) => AlertDialog(
          constraints: const BoxConstraints(maxWidth: 520),
          title: Text(strings.conversationFullMessage),
          scrollable: true,
          content:
              identical(bridge.view, view) &&
                  bridge.status == BridgeStatus.active
              ? conversationMessageText(
                  text,
                  strings,
                  highlights: item.highlights,
                  highlightColor: Theme.of(context).colorScheme.primary,
                  menuAction: _itemMenuAction(
                    view,
                    item,
                    onSelected: () => Navigator.pop(context),
                  ),
                  onQuote: quote == null
                      ? null
                      : (range) {
                          quote(range);
                          Navigator.pop(context);
                        },
                )
              : null,
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: Text(strings.close),
            ),
          ],
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final view = bridge.view;
    if (_download?.selection case final selection?
        when _currentAttachment(selection.owner, selection.item) == null) {
      _download?.control.cancel();
    }
    if (view == null || _conversation(view) != _attachmentOwner) {
      _attachmentOwner = view == null ? null : _conversation(view);
      _locating = null;
      _viewport = ConversationViewport();
      _cachePaused = false;
      _collapsedAttachments.clear();
      _checkedCachedAttachments.clear();
      _attachmentOffer?.retire();
    }
    for (final id in _expandedAttachments.keys.toList()) {
      final selection = _expandedAttachments[id]!.selection;
      if (_currentAttachment(selection.owner, selection.item) == null) {
        _collapseAttachment(id);
      }
    }
    if (_openingAttachment?.selection case final selection?
        when _currentAttachment(selection.owner, selection.item) == null) {
      _openingAttachment = null;
    }
    final draftOwner = (bridge, bridge.widgetGeneration);
    if (_draftOwner != draftOwner || bridge.status != BridgeStatus.active) {
      _draftOwner = draftOwner;
      _messageDrafts.clear();
      _quoteDraft = null;
      _backgroundView = null;
      _pendingInput = null;
      _review?.retire();
      _review = null;
      _reviewOpen = false;
      _excerptDraft = null;
    }
    if (bridge.status != BridgeStatus.active || view == null) {
      _quoteDraft = null;
      _locating = null;
      return const SizedBox.shrink();
    }
    if (!_clipboardChecked && view.attachments?.formats.isNotEmpty == true) {
      unawaited(_checkClipboard());
    }
    final menu = view.page?.menu == true;
    final anchoredMenu = menu && _backgroundView?.page?.composerAction != null;
    if (_excerptDraft case final draft?
        when !identical(draft.value.recipient, bridge.excerptRecipient)) {
      _excerptDraft = null;
    }
    final strings = widget.strings;
    final issue = switch (bridge.pluginConnectionIssue) {
      PluginConnectionIssue.packageNotSelected =>
        strings.pluginPackageNotSelected,
      PluginConnectionIssue.denied => strings.pluginConnectionDenied,
      PluginConnectionIssue.serviceUnavailable =>
        strings.pluginServiceUnavailable,
      null => null,
    };
    final code = bridge.error;
    final error =
        issue ?? (code == null ? null : strings.pluginActionError(code));
    final observed = (
      bridge.widgetGeneration,
      code,
      bridge.pluginConnectionIssue,
    );
    if (error == null) {
      _reportedError = null;
    } else if (_reportedError != observed) {
      _reportedError = observed;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted ||
            _reportedError != observed ||
            bridge.widgetGeneration != observed.$1 ||
            bridge.error != code ||
            bridge.pluginConnectionIssue != observed.$3) {
          return;
        }
        unawaited(
          showClientError(
            context,
            strings,
            error,
            presentation: issue != null || code?.endsWith('_unknown') == true
                ? ErrorPresentation.dismissibleToast
                : ErrorPresentation.timedToast,
          ),
        );
      });
    }
    if (_reviewOpen && _review != null) {
      return ReviewPage(
        review: _review!,
        strings: strings,
        onBack: () => setState(() => _reviewOpen = false),
      );
    }
    final modal = view.dialog != null;
    if (!modal && !menu) {
      _backgroundView = view;
    } else if (_backgroundView?.navigation case final navigation?
        when view.dialog?.menu == true && navigation.selected != null) {
      // The accepted menu belongs to this conversation at either width.
      _opened = (bridge, bridge.widgetGeneration, navigation.id);
    }
    if (menu && !anchoredMenu) return _pageMenu(view);
    return Stack(
      fit: StackFit.expand,
      children: [
        if (_backgroundView case final background?)
          ExcludeSemantics(
            excluding: modal,
            child: ExcludeFocus(
              excluding: modal,
              child: _buildView(
                background,
                covered: modal,
                composerMenu: anchoredMenu ? view : null,
              ),
            ),
          ),
        if (modal) _buildView(view),
      ],
    );
  }

  PluginPageMenu _pageMenu(PluginView view, [OverlayChildLayoutInfo? anchor]) =>
      PluginPageMenu(
        view: view,
        localization: view.localized(widget.strings.localeTag),
        closeLabel: widget.strings.close,
        busy: bridge.busy,
        onAction: (action) => bridge.dispatch(action, observedView: view),
        anchor: anchor,
      );

  Widget _buildView(
    PluginView view, {
    bool covered = false,
    PluginView? composerMenu,
  }) {
    final splitWidth = widget.serverWorkspace ? 550.0 : 660.0;
    final localization = view.localized(widget.strings.localeTag);
    if (view.dialog case final dialog?) {
      final close = view.actions.firstWhere(
        (action) => action.id == dialog.closeAction,
      );
      return PluginDialogPanel(
        key: ValueKey((bridge, bridge.widgetGeneration, view.input?.id)),
        view: view,
        localization: localization,
        busy: bridge.busy,
        closeLabel: widget.strings.close,
        splitWidth: splitWidth,
        onClose: () => bridge.dispatch(close, observedView: view),
        onSelect: (id) => bridge.select(view, id),
        onSubmit: (value) => bridge.submit(view, value),
        onAction: (action) => bridge.dispatch(action, observedView: view),
        onSetting: (setting, enabled) =>
            bridge.changeSetting(view, setting, enabled),
        onEntryAction: (action, id) =>
            bridge.actOnNavigationEntry(view, action, id),
        accountAvatar: bridge.accountAvatar,
      );
    }
    final text = localization?.text ?? view.text;
    final navigation = view.navigation;
    if (navigation == null) {
      return _content(view, text, composerMenu: composerMenu);
    }
    final owner = (bridge, bridge.widgetGeneration, navigation.id);
    if (view.conversation && _messageDrafts.isNotEmpty) {
      _messageDrafts.removeWhere(
        (key, _) =>
            key.$1 == navigation.id &&
            !navigation.items.any((item) => item.id == key.$2),
      );
    }
    final selected = navigation.items
        .where((item) => item.id == navigation.selected)
        .firstOrNull;
    Future<void> onSelect(String id) async {
      final accepted =
          id == navigation.selected || await bridge.select(view, id);
      if (mounted &&
          accepted &&
          owner == (bridge, bridge.widgetGeneration, navigation.id) &&
          bridge.view?.navigation?.id == navigation.id &&
          bridge.view?.navigation?.selected == id) {
        setState(() => _opened = owner);
      }
    }

    final listOnly =
        view.media == null &&
        !view.conversation &&
        selected == null &&
        view.input == null &&
        view.items.isEmpty &&
        view.actions.isNotEmpty;
    final listLabel = localization?.navigationLabel ?? navigation.label;
    return LayoutBuilder(
      builder: (context, bounds) {
        final split = bounds.maxWidth >= splitWidth;
        final detail = !split && _opened == owner && selected != null;
        final guidedEmpty =
            view.media == null &&
            widget.serverWorkspace &&
            navigation.items.isEmpty &&
            navigation.toolbarActions.length == view.actions.length &&
            view.input == null;
        final emptyPanel = guidedEmpty ? _emptyPanel(text) : null;
        final list = PluginPages(
          key: ValueKey(owner),
          navigation: navigation,
          label: listLabel,
          emptyText: localization?.navigationEmptyText ?? navigation.emptyText,
          busy: bridge.busy,
          onSelect: onSelect,
          emptyPanel: split ? null : emptyPanel,
          searchLabel: view.conversation
              ? widget.strings.searchConversations
              : null,
          clearSearchLabel: widget.strings.clearConversationSearch,
          noMatches: widget.strings.noMatchingConversations,
          unreadLabel: widget.strings.conversationUnread,
          groupLabel: widget.strings.conversationGroup,
          query: _search?.$1 == owner ? _search!.$2 : '',
          onSearch: (value) => setState(() => _search = (owner, value)),
          toolbarLabel: widget.strings.conversationActions,
          toolbarActivity: view.toolbarActivityCounts,
          actions: view.actions,
          onToolbarAction: (action) =>
              bridge.dispatch(action, observedView: view),
          actionLabels: localization?.labels ?? const {},
          cancelLabel: widget.strings.cancel,
          onEntryAction: (action, id) =>
              bridge.actOnNavigationEntry(view, action, id),
          accountAvatar: bridge.accountAvatar,
          listActions: !split && !detail && view.media != null
              ? _resourcePlayer(view)
              : listOnly
              ? Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  spacing: 8,
                  children: [
                    if (text.isNotEmpty && text != listLabel)
                      Text(text, key: const ValueKey('plugin-text')),
                    _actionButtons(view, view.actions, localization?.labels),
                  ],
                )
              : null,
        );
        if (listOnly || !split && !detail) return list;
        final content = Column(
          children: [
            if (selected != null && view.conversation)
              _ConversationHeader(
                key: const ValueKey('plugin-conversation-header'),
                title: selected.label,
                avatar: view.items.isEmpty && view.input != null
                    ? null
                    : PluginAvatar(
                        label: selected.label,
                        radius: 18,
                        group: selected.group,
                        image: bridge.accountAvatar(
                          navigation.accountIds[selected.id],
                        ),
                      ),
                onBack: detail ? _back : null,
                actions: [
                  for (final id in navigation.headerActions)
                    if (view.actions
                            .where((action) => action.id == id)
                            .firstOrNull
                        case final action?)
                      IconButton(
                        key: ValueKey('plugin-header-${action.id}'),
                        tooltip:
                            localization?.labels['action.${action.id}'] ??
                            action.label,
                        icon: Icon(
                          action.icon?.glyph ?? Icons.more_horiz_rounded,
                        ),
                        onPressed: bridge.busy || covered
                            ? null
                            : () => bridge.dispatch(action, observedView: view),
                      ),
                ],
              )
            else if (selected != null)
              Row(
                children: [
                  if (detail)
                    BackButton(
                      key: const ValueKey('plugin-page-back'),
                      onPressed: _back,
                    ),
                  Expanded(
                    child: Padding(
                      padding: EdgeInsetsDirectional.fromSTEB(
                        detail ? 0 : 20,
                        12,
                        12,
                        12,
                      ),
                      child: OverflowLabel(
                        selected.label,
                        style: Theme.of(context).textTheme.titleMedium,
                      ),
                    ),
                  ),
                ],
              ),
            Expanded(
              child:
                  emptyPanel ??
                  _content(
                    view,
                    text,
                    showEntries: selected != null,
                    compact: detail && view.conversation,
                  ),
            ),
          ],
        );
        if (!split) {
          return PopScope(
            canPop: false,
            onPopInvokedWithResult: (didPop, _) {
              if (!didPop && !covered) _back();
            },
            child: content,
          );
        }
        final defaultWidth = (bounds.maxWidth * 0.33).clamp(220.0, 312.0);
        const minWidth = PresentationPreferences.minConversationListWidth;
        final maxWidth = (bounds.maxWidth - 321).clamp(
          minWidth,
          PresentationPreferences.maxConversationListWidth,
        );
        final resize = view.conversation
            ? widget.onResizeConversationList
            : null;
        final width = view.conversation
            ? (_draggedListWidth ??
                      widget.conversationListWidth ??
                      defaultWidth)
                  .clamp(minWidth, maxWidth)
            : defaultWidth;
        final theme = Theme.of(context);
        final appearance = ClientAppearance.of(context);
        return Row(
          children: [
            SizedBox(
              width: width,
              child: resize == null
                  ? list
                  : Stack(
                      children: [
                        list,
                        PositionedDirectional(
                          top: 0,
                          bottom: 0,
                          end: 0,
                          width: 12,
                          child: ResizeEdge(
                            key: const ValueKey('resize-conversation-edge'),
                            highlightKey: const ValueKey(
                              'conversation-edge-highlight',
                            ),
                            extent: width,
                            color:
                                appearance.navigation.edgeHighlight ??
                                appearance.highlight(theme),
                            lineWidth: appearance.navigation.edgeHighlightWidth,
                            onResize: (width) => setState(
                              () => _draggedListWidth = width.clamp(
                                minWidth,
                                maxWidth,
                              ),
                            ),
                            onEnd: (commit) async {
                              final width = _draggedListWidth;
                              if (commit &&
                                  width != null &&
                                  width != widget.conversationListWidth) {
                                await resize(width);
                              }
                              if (mounted && _draggedListWidth == width) {
                                setState(() => _draggedListWidth = null);
                              }
                            },
                          ),
                        ),
                      ],
                    ),
            ),
            const VerticalDivider(width: 1),
            Expanded(child: content),
          ],
        );
      },
    );
  }

  Widget _emptyPanel(String title) => Center(
    child: SingleChildScrollView(
      padding: const EdgeInsets.symmetric(horizontal: 24, vertical: 28),
      child: Builder(
        builder: (context) {
          final theme = Theme.of(context);
          final colors = theme.colorScheme;
          return Column(
            key: const ValueKey('plugin-empty-panel'),
            mainAxisSize: MainAxisSize.min,
            children: [
              DecoratedBox(
                decoration: BoxDecoration(
                  color: colors.secondaryContainer,
                  borderRadius: BorderRadius.circular(18),
                ),
                child: Padding(
                  padding: const EdgeInsets.all(14),
                  child: Icon(
                    Icons.view_sidebar_outlined,
                    size: 26,
                    color: colors.onSecondaryContainer,
                  ),
                ),
              ),
              const SizedBox(height: 14),
              Text(
                title,
                textAlign: TextAlign.center,
                style: theme.textTheme.titleMedium,
              ),
              if (widget.emptyDetail case final detail?) ...[
                const SizedBox(height: 6),
                Text(
                  detail,
                  textAlign: TextAlign.center,
                  style: theme.textTheme.bodyMedium,
                ),
              ],
              if (widget.setupLabel case final setup?) ...[
                const SizedBox(height: 14),
                OutlinedButton.icon(
                  key: const ValueKey('plugin-account-setup'),
                  onPressed: widget.onSetup,
                  icon: const Icon(Icons.arrow_forward, size: 16),
                  label: Text(setup),
                ),
              ],
            ],
          );
        },
      ),
    ),
  );

  Widget _actionButtons(
    PluginView view,
    List<PluginAction> actions,
    Map<String, String>? labels,
  ) => Wrap(
    spacing: 10,
    runSpacing: 8,
    children: [
      for (final action in actions)
        OutlinedButton.icon(
          icon: action.icon == null ? null : Icon(action.icon!.glyph, size: 18),
          key: ValueKey('action-${action.id}'),
          onPressed: bridge.busy
              ? null
              : () => bridge.dispatch(action, observedView: view),
          label: OverflowLabel(labels?['action.${action.id}'] ?? action.label),
        ),
    ],
  );

  Widget _resourcePlayer(PluginView view) => PluginResourcePlayer(
    key: ValueKey((bridge, bridge.widgetGeneration, view)),
    media: view.media!,
    open: () => bridge.openMedia(view),
    strings: widget.strings,
  );

  Widget _content(
    PluginView view,
    String text, {
    bool showEntries = true,
    bool compact = false,
    PluginView? composerMenu,
  }) {
    final declared = showEntries ? view.input : null;
    final labels = view.localized(widget.strings.localeTag)?.labels;
    final input = declared == null || labels?['input'] == null
        ? declared
        : PluginTextInput(
            declared.id,
            labels!['input']!,
            declared.maxBytes,
            declared.suggestions,
            declared.https,
          );
    final owner = _conversation(view);
    final draft = _quoteDraft;
    if (draft != null &&
        (draft.conversation != owner ||
            !view.items.any(
              (item) =>
                  item.id == draft.source.id &&
                  item.canQuote &&
                  item.text == draft.source.text &&
                  item.attachmentSha256 == draft.source.attachmentSha256 &&
                  (item.senderId ?? item.sender) ==
                      (draft.source.senderId ?? draft.source.sender),
            ))) {
      _quoteDraft = null;
    }
    final quote = input == null ? null : _quoteDraft;
    final draftKey =
        view.conversation && input != null && owner.selected != null
        ? (view.navigation!.id, owner.selected!, input.id)
        : view.page?.compose == true && input != null
        ? ('compose', null, input.id)
        : null;
    final savedDraft = _messageDrafts[draftKey];
    final actions = view.actions
        .where(
          (action) =>
              view.navigation?.toolbarActions.contains(action.id) != true &&
              action.id != view.notificationAction &&
              view.navigation?.headerActions.contains(action.id) != true,
        )
        .toList();
    final composerAction = view.actions
        .where((action) => action.id == view.page?.composerAction)
        .firstOrNull;
    final composerStatus = view.page?.composerStatus;
    final recipient = view.page?.compose == true && input?.https != null
        ? bridge.excerptRecipient
        : null;
    final excerpt = recipient != null && _excerptDraft?.input == input?.id
        ? _excerptDraft?.value
        : null;
    Widget inputField(
      PluginTextInput input,
      double height, {
      bool widePageCompose = false,
    }) => PluginInputField(
      key: ValueKey((owner, input.maxBytes)),
      input: input,
      initialText: savedDraft == null || !input.allowsEdit(savedDraft)
          ? ''
          : savedDraft,
      onEdit: draftKey == null
          ? null
          : (text) {
              if (_draftOwner != (owner.bridge, owner.generation) ||
                  bridge != owner.bridge ||
                  bridge.widgetGeneration != owner.generation) {
                return;
              }
              if (text.isEmpty) {
                _messageDrafts.remove(draftKey);
              } else {
                _messageDrafts.remove(draftKey);
                if (_messageDrafts.length == _maxMessageDrafts) {
                  _messageDrafts.remove(_messageDrafts.keys.first);
                }
                _messageDrafts[draftKey] = text;
              }
            },
      busy: bridge.busy || composerMenu != null,
      pageCompose: view.page?.compose == true,
      widePageCompose: widePageCompose,
      composerMenu: composerMenu == null
          ? null
          : (_, anchor) => _pageMenu(composerMenu, anchor),
      composerStatus: composerStatus == null
          ? null
          : (
              label: labels?['page.composer-status'] ?? composerStatus.label,
              progress: composerStatus.progress,
            ),
      composerAction: composerAction == null
          ? null
          : (
              id: composerAction.id,
              label:
                  labels?['action.${composerAction.id}'] ??
                  composerAction.label,
              onPressed: () =>
                  bridge.dispatch(composerAction, observedView: view),
            ),
      excerpt: excerpt,
      onAttach: recipient != null && !_choosingExcerpt
          ? () => _attach(view, input.id, recipient)
          : null,
      onRemove: excerpt == null
          ? null
          : () => setState(() {
              if (identical(_excerptDraft?.value, excerpt)) {
                _excerptDraft = null;
              }
            }),
      strings: widget.strings,
      suggestionSearch: widget.strings.searchSuggestions,
      suggestionEmpty: widget.strings.noSuggestions,
      conversation: view.conversation,
      conversationAttachment: switch (view.attachments) {
        final policy? when policy.formats.isNotEmpty => (
          label: labels?['attachments.label'] ?? policy.label,
          onPressed:
              _choosingAttachment ||
                  bridge.attachmentInProgress ||
                  !allowsImageAttachments(policy.formats)
              ? null
              : () => _offerAttachments(
                  view,
                  (current) => selectAttachmentFiles(
                    current: current,
                    maxBytes: policy.maxBytes,
                    maxCount: policy.maxCount,
                    formats: policy.formats,
                    imagesOnly: true,
                  ),
                ),
          onFile: _choosingAttachment || bridge.attachmentInProgress
              ? null
              : () => _offerAttachments(
                  view,
                  (current) => selectAttachmentFiles(
                    current: current,
                    maxBytes: policy.maxBytes,
                    maxCount: policy.maxCount,
                    formats: policy.formats,
                  ),
                ),
          onPaste:
              _clipboard != null &&
                  !_choosingAttachment &&
                  !bridge.attachmentInProgress
              ? () => _offerAttachments(
                  view,
                  (current) => _clipboard!.paste(
                    maxBytes: policy.maxBytes,
                    formats: policy.formats,
                    current: current,
                  ),
                )
              : null,
        ),
        _ => null,
      },
      compact: compact,
      availableHeight: height,
      hasQuote: quote != null,
      editorExpansion: widget.editorExpansion,
      resizeLabel: widget.strings.conversationResizeEditor,
      onResizeEditor: widget.onResizeEditor,
      submit: (value) async {
        final showPending = view.page?.compose == true;
        if (showPending) setState(() => _pendingInput = (view, value));
        late final bool accepted;
        try {
          accepted = await bridge.submit(
            view,
            value,
            quote: quote?.selection,
            excerpt: excerpt,
          );
        } finally {
          if (showPending && mounted && identical(_pendingInput?.$1, view)) {
            setState(() => _pendingInput = null);
          }
        }
        if ((view.page?.compose == false ||
                (showPending && input.https != null)) &&
            bridge.view?.input?.id == input.id &&
            bridge.view?.page?.notice != null) {
          return false;
        }
        if (!accepted ||
            !mounted ||
            _draftOwner != (owner.bridge, owner.generation)) {
          return accepted;
        }
        setState(() {
          if (excerpt != null && identical(_excerptDraft?.value, excerpt)) {
            _excerptDraft = null;
          }
          if (_messageDrafts[draftKey] == value) {
            _messageDrafts.remove(draftKey);
          }
          if (identical(_quoteDraft, quote)) _quoteDraft = null;
        });
        return true;
      },
    );
    return Semantics(
      label: widget.strings.pluginContent,
      container: true,
      child: LayoutBuilder(
        builder: (context, bounds) {
          if (view.page != null) {
            final pending = identical(_pendingInput?.$1, view)
                ? _pendingInput?.$2
                : null;
            return PluginPagePanel(
              reviewLabel: widget.strings.reviewChanges,
              review: _openReview,
              reopenReview: _review == null
                  ? null
                  : () => _openReview(_review!.source, _review!.patch),
              view: view,
              text: text,
              busy: bridge.busy || composerMenu != null,
              waitingLabel: widget.strings.waitingForPluginResult,
              actionMenuLabel: widget.strings.pluginActions,
              labels: labels,
              pending: pending,
              stopRequest: pending != null && input?.https != null
                  ? (
                      label: widget.strings.stopPluginRequest,
                      onPressed: bridge.cancelHttpsRequest,
                    )
                  : null,
              editor: input == null
                  ? null
                  : inputField(
                      input,
                      bounds.maxHeight,
                      widePageCompose: bounds.maxWidth >= 640,
                    ),
              onAction: (action) => bridge.dispatch(action, observedView: view),
            );
          }
          final padding = bounds.maxWidth < 550 ? 12.0 : 20.0;
          final composerPadding = compact ? 4.0 : padding;
          final conversation = view.conversation && showEntries;
          final theme = Theme.of(context);
          final colors = theme.colorScheme;
          final appearance = ClientAppearance.of(context);
          late final itemIds = view.items.map((item) => item.id).toSet();
          Widget message(int index) {
            final item = view.items[index];
            final fileName = item.attachmentName;
            final imageFormat = attachmentImageFormat(fileName);
            final target = item.quote?.id;
            final preview = _expandedAttachments[item.id]?.content;
            final attachment = item.attachmentBytes != null;
            return ConversationMessage(
              key: ValueKey(item.id),
              items: view.items,
              index: index,
              strings: widget.strings,
              authorLabel: view.senderCaption(item, labels),
              quoteLabel: item.quote == null
                  ? null
                  : labels?['item.${item.id}.quote-author'],
              highlighted: _highlight == (owner, item.id),
              account: bridge.usesAccount ? bridge.account : null,
              image: item.text == null
                  ? null
                  : bridge.accountAvatar(item.senderId),
              onExpand: () => _showMessage(view, item),
              attachmentPreview: preview,
              attachmentTransfer:
                  _download?.selection.owner == owner &&
                      _download?.selection.item.id == item.id
                  ? _download?.control
                  : null,
              onAttachmentTap: imageFormat != null && attachment
                  ? (bridge.busy ||
                            bridge.attachmentInProgress ||
                            (preview != null && preview.image == null)
                        ? null
                        : () => _openImages(view, item))
                  : preview != null
                  ? () => setState(() {
                      _collapsedAttachments.add(item.id);
                      _collapseAttachment(item.id);
                    })
                  : attachment &&
                        !bridge.busy &&
                        !bridge.attachmentInProgress &&
                        _openingAttachment == null
                  ? () => _expandAttachment(view, item)
                  : null,
              onSaveAttachment: attachment
                  ? () => _saveAttachment(view, item)
                  : null,
              canSaveAttachment:
                  !_savingAttachment &&
                  !bridge.busy &&
                  !bridge.attachmentInProgress,
              onCopyAttachment: attachment && _clipboard != null
                  ? () => _copyAttachment(view, item)
                  : null,
              canCopyAttachment:
                  !_copyingAttachment &&
                  !bridge.busy &&
                  !bridge.attachmentInProgress &&
                  (_clipboard?.canCopy(item.attachmentBytes ?? 0) ?? false),
              onQuote: _quoteAction(view, item),
              menuAction: _itemMenuAction(view, item),
              onLocate: target != null && itemIds.contains(target)
                  ? () => _locateMessage(view, target)
                  : item.quoteAction != null
                  ? () => _openQuote(view, item)
                  : null,
            );
          }

          final upload = _upload;
          final pending = conversation && upload?.owner == owner
              ? upload
              : null;
          if (conversation) {
            _collapsedAttachments.removeWhere((id) => !itemIds.contains(id));
            WidgetsBinding.instance.addPostFrameCallback(
              (_) => _refreshPreviews(view),
            );
          }
          final slivers = <Widget>[
            if (text.isNotEmpty)
              SliverToBoxAdapter(
                child: Text(
                  text,
                  key: const ValueKey('plugin-text'),
                  style: theme.textTheme.bodyLarge,
                ),
              ),
            if (view.media != null)
              SliverToBoxAdapter(child: _resourcePlayer(view)),
            if (showEntries && view.items.isNotEmpty)
              SliverList.builder(
                key: conversation ? _viewport.key : null,
                itemCount: view.items.length,
                itemBuilder: (context, index) {
                  if (conversation) {
                    return message(view.items.length - 1 - index);
                  }
                  final item = view.items[index];
                  return Card(
                    key: ValueKey('plugin-item-${item.id}'),
                    margin: const EdgeInsets.only(top: 8),
                    child: Padding(
                      padding: const EdgeInsets.all(12),
                      child: Text(labels?['item.${item.id}'] ?? item.text!),
                    ),
                  );
                },
              ),
            if (actions.isNotEmpty)
              SliverToBoxAdapter(
                child: Padding(
                  padding: const EdgeInsets.only(top: 12),
                  child: _actionButtons(view, actions, labels),
                ),
              ),
            if (pending != null)
              SliverToBoxAdapter(
                child: PendingAttachmentCards(
                  key: const ValueKey('conversation-pending-attachments'),
                  labels: [
                    for (final file in pending.files) (file.label, file.size),
                  ],
                  control: pending.control,
                  strings: widget.strings,
                ),
              ),
          ];
          final scroll = CustomScrollView(
            reverse: conversation,
            key: ValueKey((
              bridge.widgetGeneration,
              view.navigation?.selected,
              conversation,
            )),
            slivers: [
              SliverPadding(
                padding: EdgeInsets.all(padding),
                sliver: SliverMainAxisGroup(
                  slivers: conversation ? slivers.reversed.toList() : slivers,
                ),
              ),
            ],
          );
          final selected = view.navigation?.selected;
          final emptyConversation =
              conversation &&
                  input != null &&
                  view.items.isEmpty &&
                  pending == null &&
                  actions.isEmpty &&
                  text.isNotEmpty
              ? view.navigation!.items
                    .where((item) => item.id == selected)
                    .firstOrNull
              : null;
          final content = Column(
            children: [
              Expanded(
                child: emptyConversation == null
                    ? (conversation
                          ? NotificationListener<ScrollNotification>(
                              onNotification: _onScroll,
                              child: scroll,
                            )
                          : SelectionArea(child: scroll))
                    : Center(
                        child: SingleChildScrollView(
                          padding: EdgeInsets.all(padding),
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            spacing: 8,
                            children: [
                              Text(
                                text,
                                key: const ValueKey('plugin-text'),
                                textAlign: TextAlign.center,
                                style: theme.textTheme.bodyMedium?.copyWith(
                                  color: colors.onSurfaceVariant,
                                ),
                              ),
                            ],
                          ),
                        ),
                      ),
              ),
              if (input != null)
                DecoratedBox(
                  decoration: conversation
                      ? BoxDecoration(
                          color: colors.surface,
                          border: Border(
                            top: BorderSide(color: colors.outlineVariant),
                          ),
                        )
                      : const BoxDecoration(),
                  child: ConstrainedBox(
                    constraints: BoxConstraints(maxHeight: bounds.maxHeight),
                    child: SingleChildScrollView(
                      primary: false,
                      padding: EdgeInsets.fromLTRB(
                        composerPadding,
                        compact ? 5 : 8,
                        composerPadding,
                        compact ? 5 : 12,
                      ),
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        spacing: 6,
                        children: [
                          if (quote != null)
                            Padding(
                              padding: EdgeInsets.symmetric(
                                horizontal: padding - composerPadding,
                              ),
                              child: QuotePreview(
                                key: const ValueKey('plugin-quote-draft'),
                                author: _messageAuthor(quote.source, labels),
                                text: quote.preview,
                                removeLabel:
                                    widget.strings.conversationRemoveQuote,
                                onRemove: bridge.busy
                                    ? null
                                    : () => setState(() => _quoteDraft = null),
                              ),
                            ),
                          inputField(input, bounds.maxHeight),
                        ],
                      ),
                    ),
                  ),
                ),
            ],
          );
          final surface = conversation
              ? ColoredBox(
                  color: appearance.conversationBackground(colors),
                  child: content,
                )
              : content;
          final attachments = view.attachments;
          if (!conversation ||
              attachments == null ||
              attachments.formats.isEmpty) {
            return surface;
          }
          return FileDropTarget(
            key: ValueKey(_conversation(view)),
            kind: FileDropKind.attachment,
            enabled:
                !bridge.busy &&
                !bridge.attachmentInProgress &&
                !_choosingAttachment,
            onDropped: (file) => _offerAttachments(
              view,
              (current) => readDroppedAttachment(
                file,
                current: current,
                maxBytes: attachments.maxBytes,
                formats: attachments.formats,
              ),
            ),
            child: surface,
          );
        },
      ),
    );
  }
}

class _ConversationHeader extends StatelessWidget {
  const _ConversationHeader({
    super.key,
    required this.title,
    required this.avatar,
    this.onBack,
    required this.actions,
  });

  final String title;
  final Widget? avatar;
  final VoidCallback? onBack;
  final List<Widget> actions;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Container(
      decoration: BoxDecoration(
        color: theme.colorScheme.surfaceContainerLow,
        border: Border(
          bottom: BorderSide(color: theme.colorScheme.outlineVariant),
        ),
      ),
      padding: EdgeInsetsDirectional.fromSTEB(
        onBack == null ? 20 : 4,
        8,
        16,
        8,
      ),
      child: Row(
        spacing: 10,
        children: [
          if (onBack != null)
            BackButton(
              key: const ValueKey('plugin-page-back'),
              onPressed: onBack,
            ),
          ?avatar,
          Expanded(
            child: OverflowLabel(
              title,
              style: theme.textTheme.titleMedium?.copyWith(
                fontWeight: FontWeight.w600,
              ),
            ),
          ),
          if (actions.isNotEmpty)
            Row(mainAxisSize: MainAxisSize.min, children: actions),
        ],
      ),
    );
  }
}
