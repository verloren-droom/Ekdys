import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../attachment_content.dart';
import '../../local_attachment.dart';
import '../../local_media.dart';
import '../../strings.dart';
import 'attachment_text_preview.dart';
import 'plugin_media_preview.dart';

class PluginAttachmentDialog extends StatefulWidget {
  const PluginAttachmentDialog({
    super.key,
    required this.strings,
    required this.content,
    required this.owner,
    required this.current,
    required this.fileName,
    this.byteLength,
    this.media,
  });

  final ClientStrings strings;
  final AttachmentContent content;
  final Listenable owner;
  final bool Function() current;
  final String fileName;
  final int? byteLength;
  final LocalMedia? media;

  @override
  State<PluginAttachmentDialog> createState() => _PluginAttachmentDialogState();
}

class _PluginAttachmentDialogState extends State<PluginAttachmentDialog> {
  ({AttachmentText? text, int length})? _file;
  LocalMedia? _media;
  bool _loading = true;
  bool _invalidated = false;

  Object? _read;

  @override
  void initState() {
    super.initState();
    widget.owner.addListener(_checkOwner);
    _start();
  }

  @override
  void didUpdateWidget(PluginAttachmentDialog oldWidget) {
    super.didUpdateWidget(oldWidget);
    final ownerChanged = !identical(widget.owner, oldWidget.owner);
    if (ownerChanged) {
      oldWidget.owner.removeListener(_checkOwner);
      widget.owner.addListener(_checkOwner);
    }
    if (ownerChanged || !identical(oldWidget.content, widget.content)) {
      _invalidated = false;
      _start();
    } else if (oldWidget.fileName != widget.fileName ||
        oldWidget.media != widget.media ||
        oldWidget.byteLength != widget.byteLength) {
      _start();
    } else {
      _checkOwner();
    }
  }

  void _checkOwner() {
    if (_invalidated || widget.current()) return;
    setState(() {
      _read = null;
      _file = null;
      _media = null;
      _invalidated = true;
      _loading = false;
    });
  }

  void _start() {
    if (_invalidated) return;
    _file = null;
    _media = null;
    _loading = true;
    final token = _read = Object();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_read == token) unawaited(_load(token));
    });
  }

  Future<void> _load(Object token) async {
    _checkOwner();
    if (_read != token) return;
    final content = widget.content;
    final name = widget.fileName;
    final length = widget.byteLength ?? content.size;
    LocalMedia? media;
    ({AttachmentText? text, int length})? file;
    try {
      if (localMediaFormat(name) != null) {
        if (identical(widget.media?.content, content)) media = widget.media;
      } else {
        final text = supportsFileAttachmentPreview(name)
            ? await attachmentTextPreview(content)
            : null;
        file = (text: text, length: length);
      }
    } on Exception {
      // Present a local error without including attachment contents.
    }
    if (_read != token) return;
    _checkOwner();
    if (_invalidated) return;
    setState(() {
      _read = null;
      _file = file;
      _media = media;
      _loading = false;
    });
  }

  @override
  void dispose() {
    widget.owner.removeListener(_checkOwner);
    _read = null;
    super.dispose();
  }

  Widget _titleBar(BuildContext context, int? byteLength) {
    final theme = Theme.of(context);
    final name = widget.fileName;
    final size = byteLength == null
        ? null
        : widget.strings.storageSize(byteLength);
    return Row(
      spacing: 8,
      children: [
        Expanded(
          child: Tooltip(
            message: size == null ? name : '$name · $size',
            child: Text(
              name,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: theme.textTheme.titleSmall,
            ),
          ),
        ),
        IconButton(
          key: const ValueKey('close-attachment-preview'),
          tooltip: MaterialLocalizations.of(context).closeButtonLabel,
          onPressed: () => Navigator.pop(context),
          style: IconButton.styleFrom(
            foregroundColor: theme.colorScheme.onSurfaceVariant,
            visualDensity: VisualDensity.standard,
            minimumSize: const Size.square(44),
            tapTargetSize: MaterialTapTargetSize.shrinkWrap,
          ),
          icon: const Icon(Icons.close_rounded, size: 18),
        ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final file = _file;
    final fileName = widget.fileName;
    final strings = widget.strings;
    final mediaFormat = localMediaFormat(fileName);
    if (mediaFormat != null) {
      return _mediaDialog(context, mediaFormat);
    }
    final content = switch (file) {
      (text: final text?, length: _) => ConstrainedBox(
        constraints: const BoxConstraints(minWidth: 320),
        child: AttachmentTextPreview(
          text,
          unavailable: strings.attachmentUnavailable,
        ),
      ),
      (text: null, length: _) => Text(strings.attachmentPreviewUnsupported),
      _ when _loading => const SizedBox(
        height: 96,
        child: Center(child: CircularProgressIndicator()),
      ),
      _ => Text(strings.attachmentUnavailable),
    };
    return AlertDialog(
      insetPadding: const EdgeInsets.symmetric(horizontal: 20, vertical: 16),
      constraints: const BoxConstraints(minWidth: 248, maxWidth: 656),
      backgroundColor: Theme.of(context).colorScheme.surface,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(18)),
      titlePadding: const EdgeInsetsDirectional.fromSTEB(16, 2, 6, 0),
      contentPadding: const EdgeInsets.fromLTRB(8, 0, 8, 8),
      title: _titleBar(context, file?.length ?? widget.byteLength),
      content: SingleChildScrollView(child: content),
    );
  }

  Widget _mediaDialog(BuildContext context, LocalMediaFormat format) {
    final strings = widget.strings;
    final video = format == LocalMediaFormat.video;
    return Dialog(
      insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 16),
      constraints: BoxConstraints(maxWidth: video ? 680 : 440),
      backgroundColor: Theme.of(context).colorScheme.surface,
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(20)),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsetsDirectional.fromSTEB(16, 2, 6, 0),
            child: _titleBar(context, widget.byteLength),
          ),
          Flexible(
            child: SingleChildScrollView(
              padding: const EdgeInsets.fromLTRB(8, 0, 8, 8),
              child: ClipRRect(
                borderRadius: BorderRadius.circular(12),
                child: PluginMediaPreview(
                  media: _media,
                  format: format,
                  strings: strings,
                  loading: _loading,
                  failure: _invalidated
                      ? strings.attachmentUnavailable
                      : (!_loading && _media == null
                            ? strings.attachmentPreviewUnsupported
                            : null),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}
