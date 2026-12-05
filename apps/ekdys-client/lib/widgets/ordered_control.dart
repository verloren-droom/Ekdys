import 'package:material_ui/material_ui.dart';

typedef _Drag = ({Object scope, String id});

Future<T?> showOrderedControlMenu<T>(
  BuildContext context,
  Offset position,
  List<PopupMenuEntry<T>> items,
) {
  if (ModalRoute.of(context)?.isCurrent != true) return Future.value();
  final overlay = Overlay.of(context).context.findRenderObject()! as RenderBox;
  return showMenu<T>(
    context: context,
    constraints: const BoxConstraints(minWidth: 144, maxWidth: 208),
    menuPadding: const EdgeInsets.symmetric(vertical: 4),
    position: RelativeRect.fromSize(
      overlay.globalToLocal(position) & const Size(1, 1),
      overlay.size,
    ),
    items: items,
  );
}

/// A long press moves within the group or opens a menu on the originating item.
enum _DropZone { center, before, after }

class OrderedControl extends StatefulWidget {
  const OrderedControl({
    super.key,
    required this.scope,
    required this.id,
    required this.axis,
    required this.child,
    this.onMove,
    this.canCombine,
    this.onCombine,
    this.onInsert,
    this.onDropOutside,
    this.onDropOnSelf,
    this.feedbackWidth,
    this.radius = 6,
  });

  final Object scope;
  final String id;
  final Axis axis;
  final Widget child;
  final void Function(String source, String target)? onMove;
  final bool Function(String source)? canCombine;
  final void Function(String source, String target)? onCombine;
  final void Function(String source, String target, bool after)? onInsert;
  final ValueChanged<Offset>? onDropOutside;
  final ValueChanged<Offset>? onDropOnSelf;
  final double? feedbackWidth;
  final double radius;

  @override
  State<OrderedControl> createState() => _OrderedControlState();
}

class _OrderedControlState extends State<OrderedControl> {
  _DropZone? _hover;

  _DropZone? _zone(DragTargetDetails<_Drag> drag) {
    if (widget.onInsert == null || drag.data.id == widget.id) return null;
    final box = context.findRenderObject() as RenderBox;
    final local = box.globalToLocal(drag.offset);
    final horizontal = widget.axis == Axis.horizontal;
    var fraction = horizontal
        ? local.dx / box.size.width
        : local.dy / box.size.height;
    if (horizontal && Directionality.of(context) == TextDirection.rtl) {
      fraction = 1 - fraction;
    }
    if (fraction >= 0.22 &&
        fraction <= 0.78 &&
        widget.canCombine?.call(drag.data.id) == true) {
      return _DropZone.center;
    }
    return fraction < 0.5 ? _DropZone.before : _DropZone.after;
  }

  void _highlight(_DropZone? value) {
    if (_hover != value) setState(() => _hover = value);
  }

  @override
  Widget build(BuildContext context) {
    final move = widget.onMove;
    final outside = widget.onDropOutside;
    final onSelf = widget.onDropOnSelf;
    if (move == null &&
        outside == null &&
        onSelf == null &&
        widget.onInsert == null) {
      return widget.child;
    }
    final followPointer =
        outside != null || onSelf != null || widget.onInsert != null;
    final borderRadius = BorderRadius.circular(widget.radius);
    final color = Theme.of(context).colorScheme.primary;
    bool accepts(DragTargetDetails<_Drag> details) =>
        identical(details.data.scope, widget.scope) &&
        (details.data.id == widget.id
            ? onSelf != null
            : move != null || widget.onInsert != null);
    return DragTarget<_Drag>(
      onWillAcceptWithDetails: accepts,
      onMove: widget.onInsert == null
          ? null
          : (details) {
              if (accepts(details)) _highlight(_zone(details));
            },
      onLeave: (_) => _highlight(null),
      onAcceptWithDetails: (details) {
        _highlight(null);
        if (!accepts(details)) return;
        if (details.data.id == widget.id) {
          onSelf!(details.offset);
        } else {
          switch (_zone(details)) {
            case _DropZone.center:
              widget.onCombine!(details.data.id, widget.id);
            case _DropZone.before:
              widget.onInsert!(details.data.id, widget.id, false);
            case _DropZone.after:
              widget.onInsert!(details.data.id, widget.id, true);
            case null:
              move!(details.data.id, widget.id);
          }
        }
      },
      builder: (context, candidates, _) => DecoratedBox(
        decoration: BoxDecoration(
          border: candidates.isEmpty
              ? null
              : switch (_hover) {
                  _DropZone.before when widget.axis == Axis.horizontal =>
                    BorderDirectional(
                      start: BorderSide(color: color, width: 3),
                    ),
                  _DropZone.after when widget.axis == Axis.horizontal =>
                    BorderDirectional(end: BorderSide(color: color, width: 3)),
                  _DropZone.before => Border(
                    top: BorderSide(color: color, width: 3),
                  ),
                  _DropZone.after => Border(
                    bottom: BorderSide(color: color, width: 3),
                  ),
                  _ => Border.all(color: color, width: 2),
                },
          borderRadius: _hover == _DropZone.before || _hover == _DropZone.after
              ? null
              : borderRadius,
        ),
        child: LongPressDraggable<_Drag>(
          data: (scope: widget.scope, id: widget.id),
          axis: followPointer ? null : widget.axis,
          dragAnchorStrategy: followPointer
              ? pointerDragAnchorStrategy
              : childDragAnchorStrategy,
          onDragEnd: outside == null
              ? null
              : (details) {
                  if (!details.wasAccepted) outside(details.offset);
                },
          maxSimultaneousDrags: 1,
          feedback: Material(
            elevation: 4,
            borderRadius: borderRadius,
            child: ConstrainedBox(
              constraints: widget.feedbackWidth == null
                  ? const BoxConstraints(maxWidth: 320)
                  : BoxConstraints.tightFor(width: widget.feedbackWidth),
              child: widget.child,
            ),
          ),
          childWhenDragging: Opacity(opacity: 0.35, child: widget.child),
          child: widget.child,
        ),
      ),
    );
  }
}
