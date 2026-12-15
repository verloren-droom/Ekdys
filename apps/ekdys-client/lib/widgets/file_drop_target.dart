import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

enum FileDropKind { plugin, theme, serverProfile, attachment }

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
  final FutureOr<void> Function(Object?, String?) onDropped;
  final FutureOr<void> Function(String path, bool directory)? onPathDropped;
  final Widget child;
  final Widget? highlight;

  @override
  State<FileDropTarget> createState() => _FileDropTargetState();
}

class _FileDropTargetState extends State<FileDropTarget> {
  static const _platform = MethodChannel('app.ekdys/file-drop');
  static final _targets = <int, _FileDropTargetState>{};
  static int _nextId = 0;

  int? _id;
  ModalRoute<dynamic>? _route;
  ScrollableState? _scrollable;
  ({int view, FileDropKind kind, Rect rect})? _region;
  bool _highlighted = false;
  bool _usesPaths = false;

  bool get _accepting =>
      widget.enabled &&
      (_route?.isCurrent ?? true) &&
      (!_usesPaths || widget.onPathDropped != null);

  @override
  void initState() {
    super.initState();
    unawaited(_connect());
  }

  Future<void> _connect() async {
    final String? payload;
    try {
      payload = await _platform.invokeMethod<String>('payload');
    } on MissingPluginException {
      return;
    } on PlatformException {
      return;
    }
    if (!mounted || (payload != 'path' && payload != 'files')) return;
    _usesPaths = payload == 'path';
    if (_nextId == 0) {
      _platform.setMethodCallHandler(_handle);
      WidgetsBinding.instance.addPersistentFrameCallback((_) {
        for (final target in _targets.values) {
          target._updateRegion();
        }
      });
    }
    setState(() {
      final id = _id = ++_nextId;
      _targets[id] = this;
    });
  }

  @override
  void dispose() {
    if (_id case final id?) {
      _targets.remove(id);
      _register(null);
    }
    super.dispose();
  }

  static Future<void> _handle(MethodCall call) async {
    final arguments = call.arguments;
    if (call.method == 'highlights' && arguments is List) {
      final ids = arguments.whereType<int>().toSet();
      for (final target in _targets.values) {
        final highlighted =
            target._accepting &&
            target._region != null &&
            ids.contains(target._id);
        if (target._highlighted != highlighted) {
          target.setState(() => target._highlighted = highlighted);
        }
      }
      return;
    }
    if (arguments is! Map) return;
    final target = _targets[arguments['id']];
    if (target == null) return;

    switch (call.method) {
      case 'drop':
        if (target._accepting && target._region != null) {
          if (target._usesPaths) {
            if (arguments
                case {
                  'path': final String path,
                  'directory': final bool directory,
                }
                when arguments.length == 3 &&
                    path.isNotEmpty &&
                    path.length < 32768 &&
                    File(path).isAbsolute) {
              await target.widget.onPathDropped?.call(path, directory);
            }
            return;
          }
          final name = arguments['name'];
          await target.widget.onDropped(
            arguments['files'],
            name is String ? name : null,
          );
        }
      default:
        throw MissingPluginException();
    }
  }

  void _updateRegion() {
    Rect? visible;
    if (context.findRenderObject() case final RenderBox box
        when _accepting && box.hasSize) {
      final viewport = _scrollable?.context.findRenderObject();
      final region = box.localToGlobal(Offset.zero) & box.size;
      visible = viewport is RenderBox && viewport.hasSize
          ? region.intersect(
              viewport.localToGlobal(Offset.zero) & viewport.size,
            )
          : region;
      final view = View.of(context);
      visible = visible.intersect(
        Offset.zero & (view.physicalSize / view.devicePixelRatio),
      );
      if (visible.isEmpty) visible = null;
    }
    _register(visible);
  }

  void _register(Rect? rect) {
    final region = rect == null
        ? null
        : (view: View.of(context).viewId, kind: widget.kind, rect: rect);
    if (_region == region) return;
    _region = region;
    unawaited(
      _platform
          .invokeMethod<void>('region', [
            _id,
            if (region != null) ...[
              region.kind.name,
              region.view,
              region.rect.left,
              region.rect.top,
              region.rect.width,
              region.rect.height,
            ],
          ])
          .onError<MissingPluginException>((_, _) {}),
    );
  }

  @override
  Widget build(BuildContext context) {
    if (_id == null) return widget.child;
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
