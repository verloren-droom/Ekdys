import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import '../overflow_label.dart';
import 'document_review.dart';
import 'text_patch.dart';

class ReviewPage extends StatelessWidget {
  const ReviewPage({
    super.key,
    required this.review,
    required this.strings,
    required this.onBack,
  });
  final DocumentReview review;
  final ClientStrings strings;
  final VoidCallback onBack;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: review,
    builder: (context, _) {
      final theme = Theme.of(context), colors = theme.colorScheme;
      return Material(
        color: colors.surface,
        child: Column(
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(8, 6, 16, 6),
              child: Row(
                spacing: 8,
                children: [
                  BackButton(
                    key: const ValueKey('review-back'),
                    onPressed: onBack,
                  ),
                  Expanded(
                    child: Text(
                      strings.reviewChanges,
                      style: theme.textTheme.titleMedium,
                    ),
                  ),
                  if (review.busy)
                    const SizedBox.square(
                      dimension: 18,
                      child: CircularProgressIndicator(strokeWidth: 2),
                    ),
                ],
              ),
            ),
            Divider(height: 1, color: colors.outlineVariant),
            Expanded(
              child: SingleChildScrollView(
                padding: const EdgeInsets.symmetric(
                  horizontal: 16,
                  vertical: 20,
                ),
                child: Align(
                  alignment: Alignment.topCenter,
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(maxWidth: 760),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        if (review.name case final name?)
                          Row(
                            spacing: 10,
                            children: [
                              Icon(
                                Icons.description_outlined,
                                color: colors.primary,
                              ),
                              Expanded(
                                child: OverflowLabel(
                                  name,
                                  style: theme.textTheme.titleLarge,
                                ),
                              ),
                            ],
                          )
                        else if (review.supportsEditing)
                          Align(
                            alignment: AlignmentDirectional.centerStart,
                            child: OutlinedButton.icon(
                              key: const ValueKey('review-open-file'),
                              onPressed: review.busy ? null : review.choose,
                              icon: const Icon(
                                Icons.insert_drive_file_outlined,
                                size: 18,
                              ),
                              label: Text(strings.reviewChooseFile),
                            ),
                          ),
                        if (review.savesCopy && review.document != null)
                          Align(
                            alignment: AlignmentDirectional.centerStart,
                            child: TextButton.icon(
                              key: const ValueKey('review-save-copy'),
                              onPressed:
                                  review.busy ||
                                      review.blocked ||
                                      review.applied.isEmpty ||
                                      review.copySaved
                                  ? null
                                  : review.saveCopy,
                              icon: Icon(
                                review.copySaved ? Icons.check : Icons.save_alt,
                              ),
                              label: Text(
                                review.copySaved
                                    ? strings.reviewCopySaved
                                    : strings.reviewSaveCopy,
                              ),
                            ),
                          ),
                        if (review.error case final error?)
                          Padding(
                            padding: const EdgeInsets.only(top: 10),
                            child: Semantics(
                              liveRegion: true,
                              child: Text(
                                strings.reviewError(error),
                                style: TextStyle(color: colors.error),
                              ),
                            ),
                          ),
                        if (review.blocked)
                          Align(
                            alignment: AlignmentDirectional.centerStart,
                            child: TextButton(
                              onPressed: review.busy
                                  ? null
                                  : review.resetAfterConflict,
                              child: Text(strings.reviewRestart),
                            ),
                          ),
                        const SizedBox(height: 18),
                        for (final (index, hunk) in review.patch.hunks.indexed)
                          Padding(
                            padding: const EdgeInsets.only(bottom: 12),
                            child: _HunkCard(hunk, review, strings, index),
                          ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ],
        ),
      );
    },
  );
}

class _HunkCard extends StatelessWidget {
  const _HunkCard(this.hunk, this.review, this.strings, this.index);
  final TextHunk hunk;
  final DocumentReview review;
  final ClientStrings strings;
  final int index;
  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context), colors = theme.colorScheme;
    final applied = review.applied.contains(index),
        skipped = review.skipped.contains(index);
    final mismatch =
        review.document != null && !review.document!.matching.contains(index);
    final actions = Wrap(
      spacing: 4,
      children: [
        if (!applied)
          TextButton(
            onPressed: review.busy ? null : () => review.skip(index),
            child: Text(skipped ? strings.reviewRestore : strings.reviewSkip),
          ),
        if (!skipped)
          FilledButton.tonal(
            onPressed:
                review.busy ||
                    review.blocked ||
                    review.document?.matching.contains(index) != true
                ? null
                : () => review.toggle(index),
            child: Text(applied ? strings.reviewUndo : strings.reviewApply),
          ),
      ],
    );
    final title = Wrap(
      spacing: 10,
      runSpacing: 2,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [
        Text(
          strings.reviewLines(hunk.start + 1, hunk.start + hunk.before.length),
          style: theme.textTheme.labelLarge,
        ),
        if (applied || skipped)
          Text(
            applied ? strings.reviewApplied : strings.reviewSkipped,
            style: theme.textTheme.bodySmall?.copyWith(
              color: colors.onSurfaceVariant,
            ),
          ),
      ],
    );
    var oldLine = hunk.start, newLine = hunk.newStart;
    return Material(
      clipBehavior: Clip.antiAlias,
      color: colors.surfaceContainerLow,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(12),
        side: BorderSide(color: colors.outlineVariant),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsetsDirectional.fromSTEB(12, 4, 8, 4),
            child: LayoutBuilder(
              builder: (context, box) =>
                  box.maxWidth < 330 && !skipped && !applied
                  ? Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [title, actions],
                    )
                  : Row(
                      spacing: 6,
                      children: [
                        Expanded(child: title),
                        actions,
                      ],
                    ),
            ),
          ),
          if (mismatch && !skipped)
            Padding(
              padding: const EdgeInsets.all(8),
              child: Text(
                strings.reviewHunkMismatch,
                style: TextStyle(color: colors.error),
              ),
            ),
          if (!skipped)
            SelectionArea(
              child: Column(
                children: [
                  for (final line in hunk.lines)
                    _DiffLine(
                      line,
                      line.startsWith('+') ? null : ++oldLine,
                      line.startsWith('-') ? null : ++newLine,
                    ),
                ],
              ),
            ),
        ],
      ),
    );
  }
}

class _DiffLine extends StatelessWidget {
  const _DiffLine(this.line, this.before, this.after);
  final String line;
  final int? before, after;
  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context), colors = theme.colorScheme;
    final ink = before == null
        ? colors.primary
        : after == null
        ? colors.error
        : colors.onSurfaceVariant;
    final style = theme.textTheme.bodyMedium?.copyWith(
      fontFamily: 'monospace',
      height: 1.55,
    );
    final gutter = theme.textTheme.labelSmall?.copyWith(
      fontFamily: 'monospace',
      color: colors.onSurfaceVariant,
    );
    Widget number(int? value) => ConstrainedBox(
      constraints: const BoxConstraints(minWidth: 24),
      child: Text(
        value?.toString() ?? '',
        textAlign: TextAlign.end,
        style: gutter,
      ),
    );
    return ColoredBox(
      color: before == null || after == null
          ? Color.alphaBlend(ink.withValues(alpha: .07), colors.surface)
          : colors.surface,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(8, 5, 12, 5),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 6,
          children: [
            SelectionContainer.disabled(
              child: Row(spacing: 4, children: [number(before), number(after)]),
            ),
            Text(line[0], style: style?.copyWith(color: ink)),
            Expanded(child: Text(line.substring(1), style: style)),
          ],
        ),
      ),
    );
  }
}
