import 'dart:ui' as ui;

import 'package:material_ui/material_ui.dart';

import '../../platform/attachment_export.dart';
import '../../attachment_content.dart';
import '../../local_attachment.dart';
import '../../local_image.dart';
import '../../local_media.dart';
import '../../strings.dart';
import 'plugin_attachment_dialog.dart';
import 'plugin_image_viewer.dart';

typedef AttachmentCandidate = ({
  String label,
  String? name,
  int size,
  AttachmentContent? content,
  ui.Image? thumbnail,
  String? error,
});

class PluginAttachmentConfirmation extends StatefulWidget {
  const PluginAttachmentConfirmation({
    super.key,
    required this.files,
    required this.recipient,
    required this.strings,
    required this.owner,
    required this.current,
    required this.onInvalidated,
  });

  final List<AttachmentCandidate> files;
  final String recipient;
  final ClientStrings strings;
  final Listenable owner;
  final bool Function() current;
  final VoidCallback onInvalidated;

  @override
  State<PluginAttachmentConfirmation> createState() =>
      _PluginAttachmentConfirmationState();
}

class _PluginAttachmentConfirmationState
    extends State<PluginAttachmentConfirmation> {
  late final _selected = widget.files.toList();
  bool _invalidated = false;

  @override
  void initState() {
    super.initState();
    widget.owner.addListener(_checkOwner);
    _checkOwner();
  }

  void _checkOwner() {
    if (_invalidated || widget.current()) return;
    setState(() {
      _invalidated = true;
      _selected.clear();
    });
    widget.onInvalidated();
  }

  @override
  void dispose() {
    widget.owner.removeListener(_checkOwner);
    super.dispose();
  }

  void _preview(AttachmentCandidate file) {
    final content = file.content;
    if (content == null) return;
    if (file.thumbnail != null) {
      final images = _selected
          .where((entry) => entry.thumbnail != null)
          .toList();
      showPluginImageViewer(
        context,
        strings: widget.strings,
        owner: widget.owner,
        images: [for (final entry in images) _viewerImage(entry)],
        initialIndex: images.indexOf(file),
      );
      return;
    }
    showDialog<void>(
      context: context,
      builder: (_) => PluginAttachmentDialog(
        strings: widget.strings,
        owner: widget.owner,
        current: () => mounted && !_invalidated && widget.current(),
        fileName: file.name!,
        byteLength: file.size,
        content: content,
      ),
    );
  }

  PluginViewerImage _viewerImage(AttachmentCandidate file) => (
    name: file.name,
    bytes: file.size,
    current: () =>
        mounted &&
        !_invalidated &&
        widget.current() &&
        _selected.contains(file),
    load: (current) async {
      if (!current()) return null;
      return file.content!.withBytes(
        (bytes) =>
            decodeAttachmentImage(bytes, attachmentImageFormat(file.name)!),
      );
    },
    save: (current) => saveAttachmentAs(
      file.name ?? 'image.png',
      current: current,
      read: () async => current() ? file.content!.share() : null,
    ),
  );

  @override
  Widget build(BuildContext context) {
    final strings = widget.strings;
    final colors = Theme.of(context).colorScheme;
    final narrow = MediaQuery.sizeOf(context).width < 560;
    final close = MaterialLocalizations.of(context).closeButtonLabel;
    final sendable = _selected.where((file) => file.content != null).toList();
    return AlertDialog(
      insetPadding: const EdgeInsets.symmetric(horizontal: 18, vertical: 16),
      constraints: const BoxConstraints(minWidth: 280, maxWidth: 480),
      titlePadding: const EdgeInsetsDirectional.fromSTEB(18, 12, 8, 0),
      contentPadding: const EdgeInsets.fromLTRB(12, 10, 12, 4),
      actionsPadding: const EdgeInsets.fromLTRB(16, 8, 16, 16),
      title: Row(
        children: [
          Expanded(child: Text(strings.sendAttachmentsTo(widget.recipient))),
          IconButton(
            tooltip: close,
            onPressed: () => Navigator.pop(context),
            icon: const Icon(Icons.close, size: 20),
          ),
        ],
      ),
      content: SizedBox(
        width: 440,
        child: _selected.isEmpty
            ? Padding(
                padding: const EdgeInsets.all(12),
                child: Text(strings.attachmentUnavailable),
              )
            : SingleChildScrollView(
                child: Column(
                  children: [
                    for (final (index, file) in _selected.indexed)
                      ListTile(
                        key: ValueKey('attachment-candidate-$index'),
                        dense: true,
                        contentPadding: const EdgeInsetsDirectional.fromSTEB(
                          6,
                          2,
                          0,
                          2,
                        ),
                        onTap:
                            file.content != null &&
                                (file.thumbnail != null ||
                                    attachmentMediaFormat(file.name ?? '') !=
                                        null)
                            ? () => _preview(file)
                            : null,
                        leading: SizedBox.square(
                          dimension: 42,
                          child: file.thumbnail == null
                              ? DecoratedBox(
                                  decoration: BoxDecoration(
                                    color: colors.surfaceContainerHigh,
                                    borderRadius: BorderRadius.circular(9),
                                  ),
                                  child: Icon(
                                    switch (file.content == null
                                        ? null
                                        : attachmentMediaFormat(
                                            file.name ?? '',
                                          )) {
                                      LocalMediaFormat.audio =>
                                        Icons.audiotrack_rounded,
                                      LocalMediaFormat.video =>
                                        Icons.play_circle_outline_rounded,
                                      null => Icons.insert_drive_file_outlined,
                                    },
                                    size: 21,
                                    color: file.content == null
                                        ? colors.error
                                        : colors.onSurfaceVariant,
                                    semanticLabel: file.content == null
                                        ? strings.attachmentUnavailable
                                        : null,
                                  ),
                                )
                              : ClipRRect(
                                  borderRadius: BorderRadius.circular(8),
                                  child: RawImage(
                                    image: file.thumbnail,
                                    fit: BoxFit.contain,
                                  ),
                                ),
                        ),
                        title: Text(
                          file.label,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                        ),
                        subtitle: file.error == null
                            ? Text(strings.storageSize(file.size))
                            : Text(
                                file.error!,
                                style: TextStyle(color: colors.error),
                              ),
                        trailing: IconButton(
                          tooltip: strings.removeAttachment,
                          onPressed: () {
                            if (_selected.length == 1) {
                              Navigator.pop(context);
                            } else {
                              setState(() => _selected.removeAt(index));
                            }
                          },
                          icon: const Icon(
                            Icons.remove_circle_outline,
                            size: 18,
                          ),
                        ),
                      ),
                  ],
                ),
              ),
      ),
      actions: [
        if (!narrow)
          TextButton(
            onPressed: () => Navigator.pop(context),
            child: Text(strings.cancel),
          ),
        SizedBox(
          width: narrow ? double.infinity : null,
          child: FilledButton(
            key: const ValueKey('confirm-attachment-batch'),
            onPressed: sendable.isEmpty || !widget.current()
                ? null
                : () {
                    // The upload owns the selection during the closing animation.
                    widget.owner.removeListener(_checkOwner);
                    Navigator.pop(context, sendable);
                  },
            child: Text(strings.sendAttachmentCount(sendable.length)),
          ),
        ),
      ],
    );
  }
}
