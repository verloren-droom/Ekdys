import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import '../../updates/release_asset.dart';
import '../brand_logo.dart';

class UpdateDownloadDialog extends StatelessWidget {
  const UpdateDownloadDialog({
    super.key,
    required this.product,
    required this.logo,
    required this.installedVersion,
    required this.availableVersion,
    required this.asset,
    required this.notes,
    required this.strings,
    required this.downloadLabel,
  });

  final String product;
  final String logo;
  final String installedVersion;
  final String availableVersion;
  final ReleaseAsset asset;
  final String? notes;
  final ClientStrings strings;
  final String downloadLabel;

  @override
  Widget build(BuildContext context) {
    final s = strings;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final muted = theme.textTheme.bodySmall?.copyWith(
      color: colors.onSurfaceVariant,
    );
    return AlertDialog(
      constraints: const BoxConstraints(maxWidth: 456),
      insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 20),
      backgroundColor: colors.surface,
      surfaceTintColor: Colors.transparent,
      elevation: 8,
      shape: RoundedRectangleBorder(
        side: BorderSide(color: colors.outlineVariant),
        borderRadius: BorderRadius.circular(20),
      ),
      titlePadding: const EdgeInsets.fromLTRB(22, 22, 22, 16),
      contentPadding: const EdgeInsets.symmetric(horizontal: 22),
      actionsPadding: const EdgeInsets.fromLTRB(22, 12, 22, 16),
      actionsOverflowButtonSpacing: 4,
      scrollable: true,
      semanticLabel: s.updateAvailableTitle,
      title: Row(
        children: [
          DecoratedBox(
            decoration: BoxDecoration(
              color: colors.surfaceContainerLow,
              border: Border.all(color: colors.outlineVariant),
              borderRadius: BorderRadius.circular(10),
            ),
            child: Padding(
              padding: const EdgeInsets.all(7),
              child: BrandLogo(logo, size: 28),
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              spacing: 3,
              children: [
                Text(
                  s.updateAvailableTitle,
                  style: theme.textTheme.titleLarge?.copyWith(
                    fontWeight: FontWeight.w700,
                  ),
                ),
                Text(product, style: muted),
              ],
            ),
          ),
        ],
      ),
      content: SizedBox(
        width: double.maxFinite,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 16,
          children: [
            DecoratedBox(
              decoration: BoxDecoration(
                border: Border.symmetric(
                  horizontal: BorderSide(color: colors.outlineVariant),
                ),
              ),
              child: Padding(
                padding: const EdgeInsets.symmetric(vertical: 12),
                child: Row(
                  children: [
                    Expanded(
                      child: _version(
                        context,
                        s.installedVersion,
                        installedVersion,
                        muted,
                        colors.onSurfaceVariant,
                      ),
                    ),
                    ExcludeSemantics(
                      child: Icon(
                        Icons.arrow_forward_rounded,
                        size: 16,
                        color: colors.onSurfaceVariant,
                      ),
                    ),
                    Expanded(
                      child: _version(
                        context,
                        s.availableVersion,
                        availableVersion,
                        muted,
                        colors.primary,
                        alignment: CrossAxisAlignment.end,
                      ),
                    ),
                  ],
                ),
              ),
            ),
            if (notes case final String description)
              Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 6,
                children: [
                  Text(s.updateReleaseNotes, style: theme.textTheme.titleSmall),
                  Text(
                    description,
                    style: theme.textTheme.bodyMedium?.copyWith(
                      height: 1.5,
                      color: colors.onSurfaceVariant,
                    ),
                  ),
                ],
              ),
            _packageCard(theme, muted),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          style: TextButton.styleFrom(foregroundColor: colors.onSurfaceVariant),
          child: Text(s.cancel),
        ),
        FilledButton.icon(
          onPressed: () => Navigator.pop(context, true),
          icon: const Icon(Icons.download_rounded, size: 18),
          label: Text(downloadLabel),
        ),
      ],
    );
  }

  Widget _version(
    BuildContext context,
    String label,
    String value,
    TextStyle? muted,
    Color color, {
    CrossAxisAlignment alignment = CrossAxisAlignment.start,
  }) => MergeSemantics(
    child: Column(
      crossAxisAlignment: alignment,
      spacing: 4,
      children: [
        Text(
          label,
          style: muted,
          textAlign: alignment == CrossAxisAlignment.end
              ? TextAlign.end
              : TextAlign.start,
        ),
        Text(
          value,
          textAlign: alignment == CrossAxisAlignment.end
              ? TextAlign.end
              : TextAlign.start,
          style: Theme.of(context).textTheme.titleLarge?.copyWith(
            color: color,
            fontFeatures: const [FontFeature.tabularFigures()],
            fontWeight: FontWeight.w700,
          ),
        ),
      ],
    ),
  );

  Widget _packageCard(ThemeData theme, TextStyle? muted) {
    final colors = theme.colorScheme;
    return DecoratedBox(
      decoration: BoxDecoration(
        color: colors.surfaceContainerLow,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: colors.outlineVariant),
      ),
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Row(
          children: [
            Icon(
              Icons.description_outlined,
              size: 18,
              color: colors.onSurfaceVariant,
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Wrap(
                alignment: WrapAlignment.spaceBetween,
                crossAxisAlignment: WrapCrossAlignment.center,
                spacing: 12,
                runSpacing: 3,
                children: [
                  Text(asset.name, style: theme.textTheme.bodyMedium),
                  Text(
                    formatUpdateBytes(asset.bytes, asset.bytes),
                    style: muted,
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}
