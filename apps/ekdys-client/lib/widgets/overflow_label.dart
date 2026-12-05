import 'package:material_ui/material_ui.dart';

/// Reveals the full label when the rendered line needs an ellipsis.
class OverflowLabel extends StatelessWidget {
  const OverflowLabel(this.label, {super.key, this.style, this.textAlign});

  final String label;
  final TextStyle? style;
  final TextAlign? textAlign;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, bounds) {
      final text = Text(
        label,
        style: style,
        textAlign: textAlign,
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
      );
      if (!bounds.hasBoundedWidth) return text;
      var effectiveStyle = DefaultTextStyle.of(context).style.merge(style);
      if (MediaQuery.boldTextOf(context)) {
        effectiveStyle = effectiveStyle.copyWith(fontWeight: FontWeight.bold);
      }
      final painter = TextPainter(
        text: TextSpan(text: label, style: effectiveStyle),
        textDirection: Directionality.of(context),
        textScaler: MediaQuery.textScalerOf(context),
        locale: Localizations.maybeLocaleOf(context),
        maxLines: 1,
        ellipsis: '…',
      )..layout(maxWidth: bounds.maxWidth);
      final clipped = painter.didExceedMaxLines;
      painter.dispose();
      return clipped
          ? Tooltip(
              message: label,
              triggerMode: TooltipTriggerMode.manual,
              excludeFromSemantics: true,
              child: text,
            )
          : text;
    },
  );
}
