import 'package:flutter/gestures.dart' show DragStartBehavior;
import 'package:material_ui/material_ui.dart';

class ResizeEdge extends StatefulWidget {
  const ResizeEdge({
    super.key,
    required this.highlightKey,
    required this.extent,
    required this.onResize,
    required this.onEnd,
    required this.color,
    required this.lineWidth,
    this.axis = Axis.horizontal,
    this.leftBoundary,
    this.child,
  });

  final Key highlightKey;
  final double extent;
  final ValueChanged<double> onResize;
  final ValueChanged<bool> onEnd;
  final Color color;
  final double lineWidth;
  final Axis axis;
  final double? leftBoundary;
  final Widget? child;

  @override
  State<ResizeEdge> createState() => _ResizeEdgeState();
}

class _ResizeEdgeState extends State<ResizeEdge> {
  bool _hovered = false;
  double? _startPosition;
  double _startExtent = 0;

  @override
  Widget build(BuildContext context) {
    final horizontal = widget.axis == Axis.horizontal;
    double position(Offset offset) => horizontal ? offset.dx : offset.dy;
    void start(DragStartDetails details) => setState(() {
      _startPosition = position(details.globalPosition);
      _startExtent = widget.extent;
    });
    void update(DragUpdateDetails details) {
      // The grab area sits inside the panel. At the screen edge there is no
      // room to drag the remaining distance between the pointer and the line.
      if (widget.leftBoundary case final left?) {
        final x = details.globalPosition.dx;
        widget.onResize(x <= left ? 0 : _startExtent + x - _startPosition!);
        return;
      }
      final direction =
          horizontal && Directionality.of(context) == TextDirection.ltr
          ? 1
          : -1;
      final delta = position(details.globalPosition) - _startPosition!;
      widget.onResize(_startExtent + delta * direction);
    }

    void finish(bool commit) {
      if (_startPosition == null) return;
      setState(() => _startPosition = null);
      widget.onEnd(commit);
    }

    final highlighted = _hovered || _startPosition != null;
    return MouseRegion(
      cursor: horizontal
          ? SystemMouseCursors.resizeLeftRight
          : SystemMouseCursors.resizeUpDown,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      // A recognized drag can report an end even for a cancelled pointer.
      child: Listener(
        onPointerCancel: (_) => finish(false),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          dragStartBehavior: DragStartBehavior.down,
          onHorizontalDragStart: horizontal ? start : null,
          onHorizontalDragUpdate: horizontal ? update : null,
          onHorizontalDragEnd: horizontal ? (_) => finish(true) : null,
          onHorizontalDragCancel: horizontal ? () => finish(false) : null,
          onVerticalDragStart: horizontal ? null : start,
          onVerticalDragUpdate: horizontal ? null : update,
          onVerticalDragEnd: horizontal ? null : (_) => finish(true),
          onVerticalDragCancel: horizontal ? null : () => finish(false),
          child: Align(
            alignment: horizontal
                ? AlignmentDirectional.centerEnd
                : Alignment.center,
            child: highlighted
                ? SizedBox(
                    key: widget.highlightKey,
                    width: horizontal ? widget.lineWidth : 32,
                    height: horizontal ? double.infinity : widget.lineWidth,
                    child: ColoredBox(color: widget.color),
                  )
                : widget.child,
          ),
        ),
      ),
    );
  }
}
