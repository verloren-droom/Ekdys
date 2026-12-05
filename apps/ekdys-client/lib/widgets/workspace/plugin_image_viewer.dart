import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show ValueListenable, listEquals;
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_attachments.dart';
import '../../strings.dart';
import 'attachment_transfer_progress.dart';

typedef PluginViewerImage = ({
  String? name,
  int bytes,
  bool Function() current,
  Future<ui.Image?> Function(bool Function() current) load,
  Future<void> Function(bool Function() current)? save,
});

Future<void> showPluginImageViewer(
  BuildContext context, {
  required ClientStrings strings,
  required Listenable owner,
  required List<PluginViewerImage> images,
  required int initialIndex,
  ValueListenable<AttachmentTransferControl?>? transfer,
}) => showGeneralDialog<void>(
  context: context,
  barrierDismissible: false,
  barrierColor: const Color(0xf7000000),
  transitionDuration: const Duration(milliseconds: 140),
  pageBuilder: (_, _, _) => _PluginImageViewer(
    strings: strings,
    owner: owner,
    images: images,
    initialIndex: initialIndex,
    transfer: transfer,
  ),
);

class _PluginImageViewer extends StatefulWidget {
  const _PluginImageViewer({
    required this.strings,
    required this.owner,
    required this.images,
    required this.initialIndex,
    this.transfer,
  });

  final ClientStrings strings;
  final Listenable owner;
  final List<PluginViewerImage> images;
  final int initialIndex;
  final ValueListenable<AttachmentTransferControl?>? transfer;

  @override
  State<_PluginImageViewer> createState() => _PluginImageViewerState();
}

class _PluginImageViewerState extends State<_PluginImageViewer> {
  static const _minScale = 0.5;
  static const _maxScale = 4.0;
  static const _controlColor = Color(0xff2b2b2e);

  final _transform = TransformationController();
  late int _index = widget.initialIndex;
  late List<bool> _available = _availability();
  ui.Image? _image;
  bool _loading = true;
  bool _saving = false;
  bool _saveFailed = false;

  List<bool> _availability() => [
    for (final image in widget.images) image.current(),
  ];

  @override
  void initState() {
    super.initState();
    widget.owner.addListener(_checkOwner);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) unawaited(_load(_index));
    });
  }

  void _checkOwner() {
    final available = _availability();
    if (listEquals(_available, available)) return;
    setState(() {
      _available = available;
      if (!available[_index]) {
        _image?.dispose();
        _image = null;
        _loading = false;
      }
    });
  }

  bool _current(int index) =>
      mounted &&
      _index == index &&
      ModalRoute.of(context)?.isCurrent == true &&
      widget.images[index].current();

  Future<void> _load(int index) async {
    _image?.dispose();
    _transform.value = Matrix4.identity();
    setState(() {
      _image = null;
      _index = index;
      _loading = true;
      _saveFailed = false;
    });
    ui.Image? loaded;
    try {
      if (_current(index)) {
        loaded = await widget.images[index].load(() => _current(index));
      }
    } on Exception {
      // A failed read or decode leaves the current image unavailable.
    }
    if (!_current(index)) {
      loaded?.dispose();
      if (mounted && _index == index) setState(() => _loading = false);
      return;
    }
    setState(() {
      _image = loaded;
      _loading = false;
    });
  }

  int? _neighbor(int direction) {
    for (
      var index = _index + direction;
      index >= 0 && index < _available.length;
      index += direction
    ) {
      if (_available[index]) return index;
    }
    return null;
  }

  Future<void> _save() async {
    final index = _index;
    final save = widget.images[index].save;
    if (save == null || _image == null || _saving || !_current(index)) return;
    setState(() {
      _saving = true;
      _saveFailed = false;
    });
    try {
      await save(() => _current(index));
    } on Exception {
      if (_current(index)) setState(() => _saveFailed = true);
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  @override
  void dispose() {
    widget.owner.removeListener(_checkOwner);
    _image?.dispose();
    _transform.dispose();
    super.dispose();
  }

  Widget _button(
    IconData icon,
    String label,
    VoidCallback? action,
    String id,
  ) => IconButton(
    key: ValueKey(id),
    tooltip: label,
    onPressed: action,
    icon: Icon(icon, size: 21),
    style: IconButton.styleFrom(
      foregroundColor: Colors.white,
      disabledForegroundColor: Colors.white38,
      backgroundColor: _controlColor,
      disabledBackgroundColor: _controlColor,
      minimumSize: const Size.square(44),
      visualDensity: VisualDensity.standard,
    ),
  );

  void _zoom(double scale, Size viewport) {
    final center = viewport.center(Offset.zero);
    final scene = _transform.toScene(center);
    final next = scale.clamp(_minScale, _maxScale).toDouble();
    _transform.value = Matrix4.diagonal3Values(next, next, 1)
      ..setTranslationRaw(
        center.dx - scene.dx * next,
        center.dy - scene.dy * next,
        0,
      );
  }

  Widget _zoomControls(Size viewport) => ValueListenableBuilder(
    valueListenable: _transform,
    builder: (context, matrix, _) {
      final strings = widget.strings;
      final scale = matrix.entry(0, 0);
      final ready = _image != null;
      return Material(
        color: _controlColor,
        shape: const StadiumBorder(),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 4),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              _button(
                Icons.remove,
                strings.attachmentZoomOut,
                ready && scale > _minScale + 0.001
                    ? () => _zoom(scale / 1.25, viewport)
                    : null,
                'attachment-zoom-out',
              ),
              TextButton(
                key: const ValueKey('attachment-zoom-reset'),
                onPressed: ready
                    ? () => _transform.value = Matrix4.identity()
                    : null,
                style: TextButton.styleFrom(
                  foregroundColor: Colors.white,
                  disabledForegroundColor: Colors.white38,
                ),
                child: Tooltip(
                  message: strings.attachmentZoomFit,
                  child: Text('${(scale * 100).round()}%'),
                ),
              ),
              _button(
                Icons.add,
                strings.attachmentZoomIn,
                ready && scale < _maxScale - 0.001
                    ? () => _zoom(scale * 1.25, viewport)
                    : null,
                'attachment-zoom-in',
              ),
            ],
          ),
        ),
      );
    },
  );

  Widget _imageInfo(ui.Image? image) {
    final entry = widget.images[_index];
    final strings = widget.strings;
    final name = entry.name ?? strings.pluginImage;
    final size = strings.storageSize(entry.bytes);
    return MenuAnchor(
      key: ValueKey((_index, image != null)),
      style: MenuStyle(
        alignment: AlignmentDirectional.bottomEnd,
        backgroundColor: const WidgetStatePropertyAll(_controlColor),
        surfaceTintColor: const WidgetStatePropertyAll(Colors.transparent),
        shape: WidgetStatePropertyAll(
          RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
        ),
      ),
      alignmentOffset: const Offset(-84, 4),
      menuChildren: [
        if (image != null)
          ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 260),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 4,
                children: [
                  Text(name, style: const TextStyle(color: Colors.white)),
                  Text(
                    '${image.width} × ${image.height} px · $size',
                    style: const TextStyle(color: Colors.white70),
                  ),
                ],
              ),
            ),
          ),
      ],
      builder: (context, controller, _) => _button(
        Icons.info_outline_rounded,
        strings.attachmentImageInfo,
        image == null
            ? null
            : () => controller.isOpen ? controller.close() : controller.open(),
        'preview-image-info',
      ),
    );
  }

  Widget _loadingImage() {
    const spinner = CircularProgressIndicator(color: Colors.white);
    final transfer = widget.transfer;
    if (transfer == null) return spinner;
    return ValueListenableBuilder(
      valueListenable: transfer,
      builder: (context, control, _) {
        if (control == null) return spinner;
        return ListenableBuilder(
          listenable: control,
          builder: (context, _) {
            final total = widget.images[_index].bytes;
            final progress = control.progress;
            return Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                AttachmentTransferIcon(
                  strings: widget.strings,
                  control: control,
                  progress: progress,
                  total: total,
                  color: Colors.white,
                ),
                Text(
                  attachmentTransferDetail(widget.strings, progress, total),
                  style: const TextStyle(color: Colors.white),
                ),
              ],
            );
          },
        );
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    final strings = widget.strings;
    final image = _image;
    final previous = _neighbor(-1);
    final next = _neighbor(1);
    final canNavigate = !_loading && !_saving;
    final goBack = canNavigate && previous != null
        ? () => unawaited(_load(previous))
        : null;
    final goForward = canNavigate && next != null
        ? () => unawaited(_load(next))
        : null;
    void close() => Navigator.pop(context);
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): close,
        const SingleActivator(LogicalKeyboardKey.arrowLeft): ?goBack,
        const SingleActivator(LogicalKeyboardKey.arrowRight): ?goForward,
      },
      child: Focus(
        autofocus: true,
        child: Material(
          key: const ValueKey('plugin-image-viewer'),
          type: MaterialType.transparency,
          child: SafeArea(
            minimum: const EdgeInsets.all(8),
            child: LayoutBuilder(
              builder: (context, bounds) {
                final sides = bounds.maxWidth >= 600 ? 64.0 : 6.0;
                final top = bounds.maxHeight >= 240 ? 54.0 : 38.0;
                final bottom = bounds.maxHeight >= 240 ? 58.0 : 44.0;
                final viewport = Size(
                  (bounds.maxWidth - sides * 2).clamp(0.0, double.infinity),
                  (bounds.maxHeight - top - bottom).clamp(0.0, double.infinity),
                );
                return Stack(
                  fit: StackFit.expand,
                  children: [
                    Positioned(
                      top: top,
                      bottom: bottom,
                      left: sides,
                      right: sides,
                      child: image != null
                          ? InteractiveViewer(
                              transformationController: _transform,
                              boundaryMargin: const EdgeInsets.all(
                                double.infinity,
                              ),
                              minScale: _minScale,
                              maxScale: _maxScale,
                              child: Semantics(
                                image: true,
                                label: strings.pluginImage,
                                child: RawImage(
                                  key: ValueKey(
                                    'attachment-viewer-image-$_index',
                                  ),
                                  image: image,
                                  fit: BoxFit.scaleDown,
                                  filterQuality: FilterQuality.medium,
                                ),
                              ),
                            )
                          : Center(
                              child: _loading
                                  ? _loadingImage()
                                  : Text(
                                      strings.attachmentUnavailable,
                                      textAlign: TextAlign.center,
                                      style: const TextStyle(
                                        color: Colors.white,
                                      ),
                                    ),
                            ),
                    ),
                    Align(
                      alignment: AlignmentDirectional.topEnd,
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        spacing: 8,
                        children: [
                          _imageInfo(image),
                          if (widget.images[_index].save != null)
                            _button(
                              Icons.save_alt_rounded,
                              strings.saveAttachmentAs,
                              image != null && !_saving
                                  ? () => unawaited(_save())
                                  : null,
                              'save-preview-image',
                            ),
                          _button(
                            Icons.close_rounded,
                            strings.close,
                            close,
                            'close-attachment-preview',
                          ),
                        ],
                      ),
                    ),
                    if (previous != null)
                      Align(
                        alignment: Alignment.centerLeft,
                        child: _button(
                          Icons.arrow_back,
                          strings.previousAttachmentImage,
                          goBack,
                          'previous-preview-image',
                        ),
                      ),
                    if (next != null)
                      Align(
                        alignment: Alignment.centerRight,
                        child: _button(
                          Icons.arrow_forward,
                          strings.nextAttachmentImage,
                          goForward,
                          'next-preview-image',
                        ),
                      ),
                    Align(
                      alignment: Alignment.bottomCenter,
                      child: _zoomControls(viewport),
                    ),
                    if (_saveFailed)
                      Positioned(
                        bottom: 55,
                        left: 54,
                        right: 54,
                        child: Text(
                          strings.attachmentSaveFailed,
                          textAlign: TextAlign.center,
                          style: const TextStyle(color: Colors.white),
                        ),
                      ),
                  ],
                );
              },
            ),
          ),
        ),
      ),
    );
  }
}
