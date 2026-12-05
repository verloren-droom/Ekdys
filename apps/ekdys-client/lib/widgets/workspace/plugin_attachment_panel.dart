import 'package:material_ui/material_ui.dart';

typedef AttachmentPanelAction = ({
  String id,
  IconData icon,
  String label,
  VoidCallback run,
});

class PluginAttachmentPanel extends StatelessWidget {
  const PluginAttachmentPanel({
    super.key,
    required this.actions,
    required this.onSelected,
    required this.enabled,
  });

  final List<AttachmentPanelAction> actions;
  final ValueChanged<VoidCallback> onSelected;
  final bool enabled;

  static const _columns = 4;
  static const _rows = 2;
  static const _pageSize = _columns * _rows;
  static const _gap = 4.0;
  static const _iconSize = 34.0;
  static const _labelGap = 4.0;
  static const _labelLines = 2;
  static const _tilePadding = EdgeInsets.fromLTRB(2, 6, 2, 4);
  static final _tileShape = RoundedRectangleBorder(
    borderRadius: BorderRadius.circular(10),
  );

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final label = theme.textTheme.labelMedium!;
    final colors = theme.colorScheme;
    final textScaler = MediaQuery.textScalerOf(context);
    final textDirection = Directionality.of(context);
    final locale = Localizations.maybeLocaleOf(context);
    final pageCount = (actions.length + _pageSize - 1) ~/ _pageSize;
    return Padding(
      padding: const EdgeInsets.all(4),
      child: LayoutBuilder(
        builder: (context, bounds) {
          final tileWidth =
              ((bounds.maxWidth - _gap * (_columns - 1)) / _columns)
                  .floorToDouble();
          final labelWidth = (tileWidth - _tilePadding.horizontal).clamp(
            0.0,
            double.infinity,
          );
          final painter = TextPainter(
            textDirection: textDirection,
            locale: locale,
            textScaler: textScaler,
            maxLines: _labelLines,
            ellipsis: '…',
          );
          int labelHeight = 0;
          for (final action in actions) {
            painter.text = TextSpan(text: action.label, style: label);
            painter.layout(maxWidth: labelWidth);
            final height = painter.height.ceil();
            if (height > labelHeight) labelHeight = height;
          }
          painter.dispose();
          final tileHeight =
              _tilePadding.vertical + _iconSize + _labelGap + labelHeight;
          Widget page(int index) {
            final start = index * _pageSize;
            return Align(
              alignment: AlignmentDirectional.topStart,
              child: Wrap(
                spacing: _gap,
                runSpacing: _gap,
                children: [
                  for (final action in actions.skip(start).take(_pageSize))
                    SizedBox(
                      width: tileWidth,
                      height: tileHeight,
                      child: TextButton(
                        key: ValueKey(action.id),
                        onPressed: enabled
                            ? () => onSelected(action.run)
                            : null,
                        style: TextButton.styleFrom(
                          padding: _tilePadding,
                          alignment: Alignment.topCenter,
                          minimumSize: Size.zero,
                          tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                          shape: _tileShape,
                          textStyle: label,
                          foregroundColor: colors.onSecondaryContainer,
                          backgroundColor: colors.secondaryContainer,
                          disabledBackgroundColor: colors.secondaryContainer
                              .withValues(alpha: 0.4),
                        ),
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          spacing: _labelGap,
                          children: [
                            SizedBox(
                              width: _iconSize,
                              height: _iconSize,
                              child: Icon(action.icon, size: 21),
                            ),
                            Flexible(
                              child: Text(
                                action.label,
                                textAlign: TextAlign.center,
                                maxLines: _labelLines,
                                overflow: TextOverflow.ellipsis,
                              ),
                            ),
                          ],
                        ),
                      ),
                    ),
                ],
              ),
            );
          }

          return SizedBox(
            height: tileHeight * _rows + _gap,
            child: pageCount <= 1
                ? page(0)
                : PageView.builder(
                    itemCount: pageCount,
                    itemBuilder: (_, index) => page(index),
                  ),
          );
        },
      ),
    );
  }
}
