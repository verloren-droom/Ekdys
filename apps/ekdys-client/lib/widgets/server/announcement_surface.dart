import 'package:material_ui/material_ui.dart';

import '../../bridge/server_announcement.dart';
import '../../strings.dart';
import '../../theme/theme.dart';

IconData announcementIcon(AnnouncementStyle style) => switch (style) {
  AnnouncementStyle.dialog => Icons.campaign_outlined,
  AnnouncementStyle.toast => Icons.notifications_none_outlined,
};

String announcementStyleLabel(ClientStrings strings, AnnouncementStyle style) =>
    switch (style) {
      AnnouncementStyle.dialog => strings.announcementDialog,
      AnnouncementStyle.toast => strings.announcementToast,
    };

String formatAnnouncementTime(BuildContext context, DateTime date) {
  final format = MaterialLocalizations.of(context);
  return '${format.formatCompactDate(date)} ${format.formatTimeOfDay(TimeOfDay.fromDateTime(date))}';
}

/// Shared by delivery, the user history and the administrator's preview.
class AnnouncementSurface extends StatelessWidget {
  const AnnouncementSurface({
    super.key,
    required this.style,
    required this.title,
    required this.publishedAt,
    required this.text,
    required this.strings,
    this.onClose,
  });

  final AnnouncementStyle style;
  final String title;
  final DateTime publishedAt;
  final String text;
  final ClientStrings strings;
  final VoidCallback? onClose;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final controls = ClientAppearance.of(context).controlsFor(theme.brightness);
    if (style == AnnouncementStyle.toast) {
      final snackbar = theme.snackBarTheme;
      final custom = controls['announcementToast'];
      final content = (snackbar.contentTextStyle ?? theme.textTheme.bodyMedium)
          ?.copyWith(
            color:
                custom.color('foreground') ??
                snackbar.contentTextStyle?.color ??
                colors.onInverseSurface,
            fontSize: custom.number('fontSize'),
          );
      return Material(
        color:
            custom.color('background') ??
            snackbar.backgroundColor ??
            colors.inverseSurface,
        child: Row(
          children: [
            Expanded(
              child: Padding(
                padding: EdgeInsets.symmetric(
                  horizontal: custom.number('paddingHorizontal') ?? 16,
                  vertical: custom.number('paddingVertical') ?? 14,
                ),
                child: Semantics(
                  liveRegion: true,
                  child: Text(text, style: content),
                ),
              ),
            ),
            if (onClose != null)
              IconButton(
                onPressed: onClose,
                tooltip: strings.close,
                color: content?.color ?? colors.onInverseSurface,
                icon: const Icon(Icons.close, size: 18),
              ),
          ],
        ),
      );
    }
    final custom = controls['announcementDialog'];
    final foreground = custom.color('foreground');
    return Material(
      color: custom.color('background') ?? colors.surfaceContainerHigh,
      elevation: custom.number('elevation') ?? 0,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(custom.number('radius') ?? 22),
        side: BorderSide(
          color: custom.color('border') ?? colors.outlineVariant,
          width: custom.number('borderWidth') ?? 1,
        ),
      ),
      child: Padding(
        padding: EdgeInsets.symmetric(
          horizontal: custom.number('paddingHorizontal') ?? 24,
          vertical: custom.number('paddingVertical') ?? 24,
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 16,
          children: [
            Row(
              children: [
                Container(
                  width: 44,
                  height: 44,
                  decoration: BoxDecoration(
                    color: colors.primaryContainer,
                    borderRadius: BorderRadius.circular(12),
                  ),
                  child: Icon(
                    announcementIcon(style),
                    color: colors.onPrimaryContainer,
                  ),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    spacing: 4,
                    children: [
                      Semantics(
                        header: true,
                        child: Text(
                          title,
                          style: theme.textTheme.titleLarge?.copyWith(
                            color: foreground,
                            fontSize: custom.number('titleSize'),
                          ),
                        ),
                      ),
                      Text(
                        formatAnnouncementTime(context, publishedAt),
                        semanticsLabel:
                            '${strings.announcementPublishedAt} ${formatAnnouncementTime(context, publishedAt)}',
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: foreground ?? colors.onSurfaceVariant,
                        ),
                      ),
                    ],
                  ),
                ),
              ],
            ),
            const Divider(height: 1),
            SelectableText(
              text,
              style: theme.textTheme.bodyLarge?.copyWith(
                color: foreground,
                fontSize: custom.number('bodySize'),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
