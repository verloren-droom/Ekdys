import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../platform/file_drop.dart';

export '../platform/file_drop.dart' show FileDropKind;

/// Registers the visible portion of a Flutter target with the native window.
class FileDropTarget extends StatefulWidget {
  const FileDropTarget({
    super.key,
    required this.kind,
    required this.enabled,
    required this.onDropped,
    required this.child,
    this.highlight,
    this.onPathDropped,
  });

  final FileDropKind kind;
  final bool enabled;
  final FileDropData onDropped;
  final FileDropPath? onPathDropped;
  final Widget child;
  final Widget? highlight;

  @override
  State<FileDropTarget> createState() => _FileDropTargetState();
}

class _FileDropTargetState extends State<FileDropTarget> {
  late final FileDropRegistration _registration;
  ModalRoute<dynamic>? _route;
  ScrollableState? _scrollable;
  bool _highlighted = false;

  bool get _accepting =>
      widget.enabled &&
      (_route?.isCurrent ?? true) &&
      (!_registration.paths || widget.onPathDropped != null);

  @override
  void initState() {
    super.initState();
    _registration = FileDropRegistration(
      region: _region,
      highlight: (value) {
        if (mounted && _highlighted != value) {
          setState(() => _highlighted = value);
        }
      },
      onData: (files, name) => widget.onDropped(files, name),
      onPath: (path, directory) => widget.onPathDropped?.call(path, directory),
    );
    unawaited(_connect());
  }

  Future<void> _connect() async {
    if (!await _registration.ready || !mounted) {
      _registration.dispose();
      return;
    }
    setState(() {});
    WidgetsBinding.instance.addPostFrameCallback(_afterFrame);
  }

  // Observe frames that are already needed for scrolling or animations.
  // No permanent frame callback and no idle frames are requested.
  void _afterFrame(Duration _) {
    if (!mounted) return;
    _registration.update();
    WidgetsBinding.instance.addPostFrameCallback(_afterFrame);
  }

  @override
  void dispose() {
    _registration.dispose();
    super.dispose();
  }

  FileDropRegion? _region() {
    if (!mounted || !_accepting) return null;
    final box = context.findRenderObject();
    if (box is! RenderBox || !box.attached || !box.hasSize) return null;
    final view = View.of(context);
    var rect = (box.localToGlobal(Offset.zero) & box.size).intersect(
      Offset.zero & (view.physicalSize / view.devicePixelRatio),
    );
    final viewport = _scrollable?.context.findRenderObject();
    if (viewport is RenderBox && viewport.hasSize) {
      rect = rect.intersect(
        viewport.localToGlobal(Offset.zero) & viewport.size,
      );
    }
    if (rect.isEmpty || !rect.isFinite) return null;
    return (view: view.viewId, kind: widget.kind, rect: rect);
  }

  @override
  Widget build(BuildContext context) {
    if (!_registration.connected) return widget.child;
    _route = ModalRoute.of(context);
    _scrollable = Scrollable.maybeOf(context);
    return Stack(
      fit: StackFit.passthrough,
      children: [
        widget.child,
        if (_highlighted && _accepting)
          Positioned.fill(
            key: ValueKey('file-drop-highlight-${widget.kind.name}'),
            child: IgnorePointer(
              child:
                  widget.highlight ??
                  DecoratedBox(
                    decoration: BoxDecoration(
                      borderRadius: BorderRadius.circular(10),
                      border: Border.all(
                        color: Theme.of(context).colorScheme.primary,
                        width: 2,
                      ),
                    ),
                  ),
            ),
          ),
      ],
    );
  }
}
