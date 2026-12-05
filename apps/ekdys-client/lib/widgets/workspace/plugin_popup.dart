import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

/// Keep a popup attached to its control as the viewport changes.
class PluginPopup extends StatelessWidget {
  const PluginPopup({
    super.key,
    required this.child,
    required this.width,
    required this.height,
    this.anchor,
  });

  final Widget child;
  final double width, height;
  final OverlayChildLayoutInfo? anchor;

  @override
  Widget build(BuildContext context) {
    const inset = 8.0, gap = 6.0;
    final info = anchor;
    if (info != null) {
      final rect = MatrixUtils.transformRect(
        info.childPaintTransform,
        Offset.zero & info.childSize,
      );
      final availableWidth = math.min(
        width,
        info.overlaySize.width - 2 * inset,
      );
      if (rect.isFinite && availableWidth > 0) {
        final above = rect.top - gap - inset;
        final below = info.overlaySize.height - rect.bottom - gap - inset;
        final openAbove = above >= 100 || above >= below;
        final availableHeight = math.min(height, openAbove ? above : below);
        final left = Directionality.of(context) == TextDirection.ltr
            ? rect.right - availableWidth
            : rect.left;
        if (availableHeight > 0) {
          return Positioned(
            left: left.clamp(
              inset,
              info.overlaySize.width - availableWidth - inset,
            ),
            top: openAbove ? null : rect.bottom + gap,
            bottom: openAbove ? info.overlaySize.height - rect.top + gap : null,
            width: availableWidth,
            child: ConstrainedBox(
              constraints: BoxConstraints(maxHeight: availableHeight),
              child: child,
            ),
          );
        }
      }
    }
    return Align(
      child: Padding(
        padding: const EdgeInsets.all(inset),
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: width, maxHeight: height),
          child: SizedBox(width: double.infinity, child: child),
        ),
      ),
    );
  }
}
