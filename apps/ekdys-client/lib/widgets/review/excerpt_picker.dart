import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

import '../../bridge/https_request.dart';
import '../../display_text.dart';
import '../../platform/selected_file.dart';
import '../../strings.dart';
import '../overflow_label.dart';

/// Local preview; only the explicitly confirmed lines are returned to the composer.
Future<LocalExcerpt?> chooseExcerpt(
  BuildContext context,
  ClientStrings strings,
  ExcerptDestination recipient,
  Listenable owner,
  bool Function() current,
) async {
  final file = await pickDocument(
    limit: 1024 * 1024,
    error: 'document_format',
    current: () => context.mounted && current(),
  );
  if (file == null) return null;
  final String text;
  try {
    text = utf8.decode(file.bytes).replaceAll('\r\n', '\n');
  } finally {
    file.bytes.fillRange(0, file.bytes.length, 0);
  }
  if (text.contains(RegExp(r'[\x00-\x08\x0b-\x1f\x7f-\x9f]'))) {
    throw const FormatException('document_format');
  }
  if ('\n'.allMatches(text).take(100001).length > 100000) {
    throw const FormatException('document_format');
  }
  final lines = text.split('\n');
  if (lines.last.isEmpty) lines.removeLast();
  if (lines.isEmpty) throw const FormatException('document_format');
  if (!context.mounted || !current()) return null;
  final navigator = Navigator.of(context, rootNavigator: true);
  final route = DialogRoute<LocalExcerpt>(
    context: context,
    builder: (_) => ExcerptPicker(
      lines: lines,
      name: visibleManifestText(file.name),
      recipient: recipient,
      strings: strings,
    ),
  );
  void dismiss() {
    if (route.isActive) navigator.removeRoute(route);
  }

  void check() {
    if (!current()) scheduleMicrotask(dismiss);
  }

  owner.addListener(check);
  try {
    return await navigator.push(route);
  } finally {
    owner.removeListener(check);
  }
}

class ExcerptPicker extends StatefulWidget {
  const ExcerptPicker({
    super.key,
    required this.lines,
    required this.name,
    required this.recipient,
    required this.strings,
  });
  final List<String> lines;
  final String name;
  final ExcerptDestination recipient;
  final ClientStrings strings;
  @override
  State<ExcerptPicker> createState() => _ExcerptPickerState();
}

class _ExcerptPickerState extends State<ExcerptPicker> {
  int? anchor, end;
  bool extending = false;
  int get start => math.min(anchor!, end!);
  int get last => math.max(anchor!, end!);
  void select(int i) => setState(() {
    if (!extending) {
      anchor = i;
      end = i;
    } else {
      end = i;
    }
    extending = !extending;
  });
  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context),
        colors = theme.colorScheme,
        s = widget.strings;
    final excerpt =
        anchor == null ||
            last - start >= LocalExcerpt.maxLines ||
            widget.lines
                    .getRange(start, last + 1)
                    .fold<int>(0, (n, line) => n + line.length) >
                LocalExcerpt.maxBytes
        ? null
        : LocalExcerpt(
            widget.recipient,
            widget.name,
            start + 1,
            widget.lines.getRange(start, last + 1).join('\n'),
          );
    return AlertDialog(
      insetPadding: const EdgeInsets.symmetric(horizontal: 14, vertical: 22),
      title: Text(s.excerptSelect),
      backgroundColor: colors.surface,
      content: SizedBox(
        width: 600,
        height: 400,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            OverflowLabel(widget.name, style: theme.textTheme.titleSmall),
            const SizedBox(height: 6),
            Text(s.excerptRangeHelp, style: theme.textTheme.bodySmall),
            const SizedBox(height: 8),
            Expanded(
              child: ListView.builder(
                itemCount: widget.lines.length,
                itemBuilder: (context, i) {
                  final selected = anchor != null && i >= start && i <= last;
                  final source = widget.lines[i];
                  final line = source.length > LocalExcerpt.maxBytes
                      ? '${source.substring(0, 1024)}…'
                      : source;
                  return Material(
                    color: selected ? colors.primaryContainer : colors.surface,
                    child: InkWell(
                      key: ValueKey(('excerpt-line', i + 1)),
                      onTap: () => select(i),
                      child: Padding(
                        padding: const EdgeInsets.symmetric(
                          vertical: 6,
                          horizontal: 8,
                        ),
                        child: Row(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          spacing: 12,
                          children: [
                            SizedBox(
                              width: 40,
                              child: Text(
                                '${i + 1}',
                                textAlign: TextAlign.end,
                                style: theme.textTheme.labelSmall,
                              ),
                            ),
                            Expanded(
                              child: Text(
                                visibleManifestText(
                                  line.replaceAll('\t', '    '),
                                ),
                                style: theme.textTheme.bodyMedium?.copyWith(
                                  fontFamily: 'monospace',
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                    ),
                  );
                },
              ),
            ),
            const Divider(),
            if (anchor != null)
              Text(
                excerpt?.valid == true
                    ? s.reviewLines(start + 1, last + 1)
                    : s.excerptTooLarge,
                style: theme.textTheme.labelMedium?.copyWith(
                  color: excerpt?.valid == true
                      ? colors.onSurface
                      : colors.error,
                ),
              ),
            Text(
              '${widget.recipient.profile.label} · ${widget.recipient.profile.recipient}',
              style: theme.textTheme.bodySmall,
            ),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(s.cancel),
        ),
        FilledButton(
          onPressed: excerpt?.valid == true
              ? () => Navigator.pop(context, excerpt)
              : null,
          child: Text(s.excerptAttach),
        ),
      ],
    );
  }
}
