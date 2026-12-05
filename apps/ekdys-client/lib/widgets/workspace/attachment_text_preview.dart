import 'package:material_ui/material_ui.dart';

class AttachmentTextPreview extends StatelessWidget {
  const AttachmentTextPreview(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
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
        child: SelectableText(
          text,
          minLines: 1,
          maxLines: 8,
          style: theme.textTheme.bodyMedium?.copyWith(
            color: colors.onSurface,
            fontFamily: 'monospace',
            fontFamilyFallback: const ['Menlo', 'Consolas', 'DejaVu Sans Mono'],
            height: 1.45,
            letterSpacing: 0,
          ),
        ),
      ),
    );
  }
}
