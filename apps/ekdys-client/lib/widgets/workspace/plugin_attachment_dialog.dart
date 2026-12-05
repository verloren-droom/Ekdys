import 'dart:async';
import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import '../../local_attachment.dart';
import '../../local_media.dart';
import '../../strings.dart';
import 'attachment_text_preview.dart';
import 'plugin_media_preview.dart';

class PluginAttachmentDialog extends StatefulWidget {
  const PluginAttachmentDialog({
    super.key,
    required this.strings,
    required this.load,
    required this.owner,
    required this.current,
    required this.fileName,
    this.byteLength,
  });

  final ClientStrings strings;
  final Future<Uint8List?> Function(bool Function() current) load;
  final Listenable owner;
  final bool Function() current;
  final String fileName;
  final int? byteLength;

  @override
  State<PluginAttachmentDialog> createState() => _PluginAttachmentDialogState();
}

class _PluginAttachmentDialogState extends State<PluginAttachmentDialog> {
  ({String? text, int length})? _file;
  Uint8List? _media;
  bool _loading = true;
  bool _invalidated = false;

  @override
  void initState() {
    super.initState();
    widget.owner.addListener(_checkOwner);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) unawaited(_load());
    });
  }

  void _checkOwner() {
    if (_invalidated || widget.current()) return;
    _clearMedia();
    setState(() {
      _file = null;
      _invalidated = true;
      _loading = false;
    });
  }

  bool _current() => mounted && !_invalidated && widget.current();

  void _clearMedia() {
    final bytes = _media;
    bytes?.fillRange(0, bytes.length, 0);
    _media = null;
  }

  Future<void> _load() async {
    Uint8List? bytes;
    Uint8List? media;
    ({String? text, int length})? file;
    try {
      if (!_current()) {
        _checkOwner();
        return;
      }
      final fileName = widget.fileName;
      final byteLength = widget.byteLength;
      if (byteLength != null && !supportsFileAttachmentPreview(fileName)) {
        file = (text: null, length: byteLength);
      } else {
        bytes = await widget.load(_current);
        if (bytes != null && _current()) {
          file = (
            text: fileAttachmentPreview(fileName, bytes),
            length: bytes.length,
          );
          if (attachmentMediaFormat(fileName) != null &&
              supportsLocalMediaPlayback) {
            media = bytes;
            bytes = null;
          }
        }
      }
    } catch (_) {
      // Present a local error without including attachment contents.
    } finally {
      bytes?.fillRange(0, bytes.length, 0);
    }
    if (!_current()) {
      media?.fillRange(0, media.length, 0);
      if (mounted) _checkOwner();
      return;
    }
    setState(() {
      _file = file;
      _media = media;
      _loading = false;
    });
  }

  @override
  void dispose() {
    widget.owner.removeListener(_checkOwner);
    _clearMedia();
    _file = null;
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
    final mediaFormat = attachmentMediaFormat(fileName);
    if (mediaFormat != null && supportsLocalMediaPlayback) {
      return _mediaDialog(context, mediaFormat);
    }
    final content = switch (file) {
      (text: final text?, length: _) => ConstrainedBox(
        constraints: const BoxConstraints(minWidth: 320),
        child: AttachmentTextPreview(text),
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
                  bytes: _media,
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
