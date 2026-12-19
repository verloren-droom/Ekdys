import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';

import '../../bridge/plugin_view.dart';

/// The sliver starts at the newest message. Only mounted rows have geometry.
final class ConversationViewport {
  final key = GlobalKey();

  RenderSliverMultiBoxAdaptor? get _list {
    final render = key.currentContext?.findRenderObject();
    return render is RenderSliverMultiBoxAdaptor && render.attached
        ? render
        : null;
  }

  bool get scrolling {
    final context = key.currentContext;
    return context != null &&
        Scrollable.of(context).position.isScrollingNotifier.value;
  }

  /// Keep a player alive only while its row remains in the sliver's cache.
  Iterable<PluginListItem> retainedAttachments(
    List<PluginListItem> items, {
    required String? player,
  }) sync* {
    final list = _list;
    if (list == null) return;
    final viewport = RenderAbstractViewport.maybeOf(list);
    if (viewport == null) return;
    for (var row = list.firstChild; row != null; row = list.childAfter(row)) {
      final index = items.length - 1 - list.indexOf(row);
      if (index < 0) continue;
      final item = items[index];
      if (item.attachmentBytes == null) continue;
      final bounds = MatrixUtils.transformRect(
        row.getTransformTo(viewport),
        row.paintBounds,
      );
      if (item.id == player || viewport.paintBounds.overlaps(bounds)) {
        yield item;
      }
    }
  }

  /// Rows have variable height. Advance by a viewport only on explicit
  /// navigation, then use the exact row geometry once it enters the cache.
  Future<bool> reveal(int index, bool Function() current) async {
    int? direction;
    double? previous;
    while (current()) {
      final list = _list;
      final first = list?.firstChild;
      if (list == null || first == null) return false;
      final position = Scrollable.of(key.currentContext!).position;
      for (RenderBox? row = first; row != null; row = list.childAfter(row)) {
        if (list.indexOf(row) != index) continue;
        await position.ensureVisible(
          row,
          alignment: 0.4,
          duration: const Duration(milliseconds: 220),
          curve: Curves.easeOutCubic,
        );
        return current();
      }
      final step = index < list.indexOf(first) ? -1 : 1;
      direction ??= step;
      // A relayout can change the estimated extent. Never oscillate between
      // estimates or keep seeking when the scroll position stops advancing.
      if (direction != step ||
          (previous != null && (position.pixels - previous) * step <= 0)) {
        return false;
      }
      previous = position.pixels;
      final next = (position.pixels + direction * position.viewportDimension)
          .clamp(position.minScrollExtent, position.maxScrollExtent)
          .toDouble();
      if (next == position.pixels) return false;
      position.jumpTo(next);
      await WidgetsBinding.instance.endOfFrame;
    }
    return false;
  }
}
