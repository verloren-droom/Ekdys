import 'package:material_ui/material_ui.dart';

import '../review/text_patch.dart';

/// Render bounded plain text. Fences change typography only.
class PluginPageText extends StatelessWidget {
  const PluginPageText(
    this.text, {
    super.key,
    required this.reviewLabel,
    this.review,
  });
  final String reviewLabel;
  final void Function(String, TextPatch)? review;
  final String text;

  static final _fence = RegExp(r'^```([a-zA-Z0-9_+#.-]{0,24})$');
  static const _maxCodeBlocks = 8;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final prose = theme.textTheme.bodyLarge?.copyWith(height: 1.65);
    if (!text.contains('```')) return SelectableText(text, style: prose);
    final blocks = <Widget>[];
    final lines = <String>[];
    String? language;
    var codeBlocks = 0;
    void flush({bool complete = false}) {
      final content = lines.join('\n');
      lines.clear();
      if (language == null) {
        if (content.trim().isNotEmpty) {
          blocks.add(SelectableText(content.trim(), style: prose));
        }
      } else {
        final patch =
            complete &&
                review != null &&
                (language == 'diff' || language == 'patch')
            ? TextPatch.parse(content)
            : null;
        blocks.add(
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
            decoration: BoxDecoration(
              color: theme.colorScheme.surfaceContainerLow,
              border: Border.all(color: theme.colorScheme.outlineVariant),
              borderRadius: BorderRadius.circular(12),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (patch != null)
                  Align(
                    alignment: AlignmentDirectional.centerEnd,
                    child: TextButton.icon(
                      key: ValueKey(('review-patch', blocks.length)),
                      onPressed: () => review!(content, patch),
                      icon: const Icon(Icons.difference_outlined, size: 17),
                      label: Text(reviewLabel),
                    ),
                  )
                else if (language.isNotEmpty) ...[
                  Text(
                    language,
                    style: theme.textTheme.labelSmall?.copyWith(
                      color: theme.colorScheme.onSurfaceVariant,
                    ),
                  ),
                  const SizedBox(height: 6),
                ],
                SelectableText(
                  content,
                  style: theme.textTheme.bodyMedium?.copyWith(
                    fontFamily: 'monospace',
                    height: 1.55,
                  ),
                ),
              ],
            ),
          ),
        );
      }
    }

    for (final line in text.split('\n')) {
      final opening = language == null && codeBlocks < _maxCodeBlocks
          ? _fence.firstMatch(line.trimRight())
          : null;
      if (language != null && line.trimRight() == '```') {
        flush(complete: true);
        language = null;
      } else if (opening != null) {
        flush();
        language = opening[1]!;
        codeBlocks++;
      } else {
        lines.add(line);
      }
    }
    flush();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 12,
      children: blocks,
    );
  }
}
