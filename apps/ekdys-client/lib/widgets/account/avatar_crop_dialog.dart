import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:material_ui/material_ui.dart';

import '../../account/account_avatar.dart';
import '../../strings.dart';

class AvatarCropDialog extends StatefulWidget {
  const AvatarCropDialog({
    super.key,
    required this.bytes,
    required this.strings,
  });

  final Uint8List bytes;
  final ClientStrings strings;

  @override
  State<AvatarCropDialog> createState() => _AvatarCropDialogState();
}

class _AvatarCropDialogState extends State<AvatarCropDialog> {
  var _crop = const AvatarCrop();
  ui.Image? _preview;
  bool _failed = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    try {
      final preview = await avatarCropPreview(widget.bytes);
      if (mounted) {
        setState(() => _preview = preview);
      } else {
        preview.dispose();
      }
    } on Object {
      if (mounted) setState(() => _failed = true);
    }
  }

  @override
  void dispose() {
    _preview?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final strings = widget.strings;
    final image = _preview;
    return AlertDialog(
      scrollable: true,
      title: Text(strings.accountCropAvatar),
      content: image == null
          ? _failed
                ? Text(strings.accountAvatarFailed)
                : const LinearProgressIndicator()
          : SizedBox(
              width: 264,
              child: LayoutBuilder(
                builder: (context, limits) {
                  final side = math.min(limits.maxWidth, 200.0);
                  return Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      GestureDetector(
                        onPanUpdate: (event) => setState(() {
                          _crop = _crop.move(image, side, event.delta);
                        }),
                        child: ClipOval(
                          child: CustomPaint(
                            size: Size.square(side),
                            painter: _AvatarCropPainter(image, _crop),
                          ),
                        ),
                      ),
                      const SizedBox(height: 12),
                      Semantics(
                        label: strings.accountAvatarZoom,
                        child: Slider(
                          value: _crop.zoom,
                          min: 1,
                          max: 4,
                          onChanged: (zoom) => setState(() {
                            _crop = AvatarCrop(
                              zoom: zoom,
                              position: _crop.position,
                            );
                          }),
                        ),
                      ),
                    ],
                  );
                },
              ),
            ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(strings.cancel),
        ),
        FilledButton(
          onPressed: image == null ? null : () => Navigator.pop(context, _crop),
          child: Text(strings.save),
        ),
      ],
    );
  }
}

class _AvatarCropPainter extends CustomPainter {
  const _AvatarCropPainter(this.image, this.crop);
  final ui.Image image;
  final AvatarCrop crop;

  @override
  void paint(Canvas canvas, Size size) => canvas.drawImageRect(
    image,
    crop.source(image),
    Offset.zero & size,
    Paint()..filterQuality = FilterQuality.medium,
  );

  @override
  bool shouldRepaint(_AvatarCropPainter old) =>
      old.image != image || old.crop != crop;
}
