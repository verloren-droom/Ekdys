import 'package:material_ui/material_ui.dart';

import '../../attachment_content.dart';
import '../../local_attachment.dart';

class AttachmentTextPreview extends StatefulWidget {
  const AttachmentTextPreview(
    this.text, {
    required this.unavailable,
    super.key,
  });

  final AttachmentText text;
  final String unavailable;

  @override
  State<AttachmentTextPreview> createState() => _AttachmentTextPreviewState();
}

class _AttachmentTextPreviewState extends State<AttachmentTextPreview> {
  int _index = 0;
  String? _page;
  bool _loading = false;

  Future<void> _show(int index) async {
    final source = widget.text.source!;
    setState(() => _loading = true);
    try {
      final page = index == 0
          ? widget.text.first
          : await attachmentTextPage(source, index);
      if (!mounted || source != widget.text.source) return;
      setState(() {
        _index = index;
        _page = page;
      });
    } on Exception {
      if (mounted && source == widget.text.source) {
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(widget.unavailable)));
      }
    } finally {
      if (mounted) setState(() => _loading = false);
    }
  }

  @override
  void didUpdateWidget(AttachmentTextPreview oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.text != widget.text) {
      _page = null;
      _index = 0;
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final source = widget.text.source;
    final pages = source == null
        ? 1
        : (source.size - 1) ~/ AttachmentContent.blockBytes + 1;
    final labels = MaterialLocalizations.of(context);
    return DecoratedBox(
      decoration: BoxDecoration(
        color: Color.alphaBlend(
          colors.onSurface.withValues(alpha: 0.045),
          colors.surface,
        ),
        border: Border.all(
          color: colors.onSurface.withValues(alpha: 0.10),
          width: 0.5,
        ),
        borderRadius: BorderRadius.circular(12),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Flexible(
              child: SelectableText(
                _page ?? widget.text.first,
                key: ValueKey(_index),
                minLines: 1,
                maxLines: 8,
                style: theme.textTheme.bodyMedium?.copyWith(
                  color: colors.onSurface,
                  fontFamily: 'monospace',
                  fontFamilyFallback: const [
                    'Menlo',
                    'Consolas',
                    'DejaVu Sans Mono',
                  ],
                  height: 1.45,
                  letterSpacing: 0,
                ),
              ),
            ),
            if (pages > 1)
              Row(
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  IconButton(
                    tooltip: labels.previousPageTooltip,
                    icon: const Icon(Icons.chevron_left),
                    onPressed: _loading || _index == 0
                        ? null
                        : () => _show(_index - 1),
                  ),
                  Text('${_index + 1} / $pages'),
                  IconButton(
                    tooltip: labels.nextPageTooltip,
                    icon: const Icon(Icons.chevron_right),
                    onPressed: _loading || _index + 1 == pages
                        ? null
                        : () => _show(_index + 1),
                  ),
                ],
              ),
          ],
        ),
      ),
    );
  }
}
