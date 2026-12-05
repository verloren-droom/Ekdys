import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_attachments.dart';
import '../../strings.dart';

String attachmentTransferDetail(
  ClientStrings strings,
  AttachmentTransferProgress progress,
  int total, {
  int offset = 0,
}) {
  final transferred = (progress.bytes - offset).clamp(0, total);
  final size =
      '${strings.storageSize(transferred)}/${strings.storageSize(total)}';
  if (progress.publishing) return '$size · ${strings.attachmentPublishing}';
  if (progress.paused) return '$size · ${strings.attachmentTransferPaused}';
  return '$size · ${strings.attachmentTransferSpeed(progress.bytesPerSecond)}';
}

class AttachmentTransferIcon extends StatelessWidget {
  const AttachmentTransferIcon({
    super.key,
    required this.strings,
    required this.control,
    required this.progress,
    required this.total,
    required this.color,
    this.offset = 0,
  });

  final ClientStrings strings;
  final AttachmentTransferControl control;
  final AttachmentTransferProgress progress;
  final int total;
  final int offset;
  final Color color;

  @override
  Widget build(BuildContext context) {
    final bytes = (progress.bytes - offset).clamp(0, total);
    return IconButton(
      tooltip: progress.publishing
          ? strings.attachmentPublishing
          : progress.paused
          ? strings.attachmentResumeTransfer
          : strings.attachmentPauseTransfer,
      onPressed: !progress.publishing ? control.togglePause : null,
      padding: EdgeInsets.zero,
      constraints: const BoxConstraints.tightFor(width: 44, height: 44),
      icon: SizedBox.square(
        dimension: 28,
        child: Stack(
          alignment: Alignment.center,
          fit: StackFit.expand,
          children: [
            CircularProgressIndicator(
              value: progress.publishing ? null : bytes / total,
              color: color,
              backgroundColor: color.withValues(alpha: 0.19),
              strokeWidth: 2,
            ),
            Center(
              child: Icon(
                progress.publishing
                    ? Icons.more_horiz_rounded
                    : progress.paused
                    ? Icons.play_arrow_rounded
                    : Icons.pause_rounded,
                size: 16,
                color: color,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class PendingAttachmentCards extends StatelessWidget {
  const PendingAttachmentCards({
    super.key,
    required this.labels,
    required this.control,
    required this.strings,
  });

  final List<(String, int)> labels;
  final AttachmentTransferControl control;
  final ClientStrings strings;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return ListenableBuilder(
      listenable: control,
      builder: (context, _) {
        final progress = control.progress;
        var offset = 0;
        final cards = <Widget>[];
        for (final (index, (name, bytes)) in labels.indexed) {
          final active =
              offset <= progress.bytes &&
              (progress.bytes < offset + bytes || index == labels.length - 1);
          final detail = attachmentTransferDetail(
            strings,
            progress,
            bytes,
            offset: offset,
          );
          cards.add(
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 300),
              child: Material(
                color: colors.primaryContainer,
                borderRadius: BorderRadius.circular(12),
                child: Padding(
                  padding: const EdgeInsetsDirectional.fromSTEB(4, 4, 12, 4),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    spacing: 4,
                    children: [
                      if (active)
                        AttachmentTransferIcon(
                          strings: strings,
                          control: control,
                          progress: progress,
                          total: bytes,
                          offset: offset,
                          color: colors.onPrimaryContainer,
                        )
                      else
                        SizedBox.square(
                          dimension: 44,
                          child: Icon(
                            progress.bytes >= offset + bytes
                                ? Icons.check_rounded
                                : Icons.schedule_rounded,
                            color: colors.onPrimaryContainer,
                            size: 20,
                          ),
                        ),
                      Flexible(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          mainAxisSize: MainAxisSize.min,
                          spacing: 2,
                          children: [
                            Text(
                              name,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: theme.textTheme.labelMedium?.copyWith(
                                color: colors.onPrimaryContainer,
                              ),
                            ),
                            Text(
                              active ? detail : strings.storageSize(bytes),
                              style: theme.textTheme.labelSmall?.copyWith(
                                color: colors.onPrimaryContainer,
                              ),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          );
          offset += bytes;
        }
        return Column(
          crossAxisAlignment: CrossAxisAlignment.end,
          spacing: 4,
          children: cards,
        );
      },
    );
  }
}
