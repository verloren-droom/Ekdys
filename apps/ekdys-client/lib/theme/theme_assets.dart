import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import '../local_image.dart';
import 'theme.dart';
import 'theme_package.dart';

final storedThemeImage = RegExp(r'^assets/[a-f0-9]{64}\.(png|jpg|jpeg)$');

abstract class ThemeImageStore {
  const ThemeImageStore();

  Future<void> install(
    Map<String, Uint8List> pictures, {
    required int limit,
    required Set<String> created,
  });
  Future<Uint8List> read(String name);
  Future<void> remove(String name);

  Future<int> verify(String name) async {
    final bytes = await read(name);
    await validateThemeImage(name, bytes);
    return bytes.length;
  }

  ImageProvider image(
    String name,
    double physicalSide, {
    required bool background,
  }) {
    final pixels = background
        ? (physicalSide / 512).ceil().clamp(1, 4) * 512
        : physicalSide.ceil().clamp(1, 128);
    return _ThemeImageProvider((this, name, pixels));
  }
}

// Check the bytes actually used for display, even if a file changed since
// selection. The cache key holds only the store, digest and decode size.
typedef _ImageKey = (ThemeImageStore, String, int);

final class _ThemeImageProvider extends ImageProvider<_ImageKey> {
  const _ThemeImageProvider(this.key);
  final _ImageKey key;

  @override
  bool operator ==(Object other) =>
      other is _ThemeImageProvider && key == other.key;

  @override
  int get hashCode => key.hashCode;

  @override
  Future<_ImageKey> obtainKey(ImageConfiguration configuration) =>
      SynchronousFuture(key);

  @override
  ImageStreamCompleter loadImage(_ImageKey key, ImageDecoderCallback decode) {
    final stream = OneFrameImageStreamCompleter(_read(key));
    // Share a display size across visible windows, then release its pixels.
    // Failed reads must also drop the pending cache entry to allow recovery.
    final cache = PaintingBinding.instance.imageCache;
    stream.addOnLastListenerRemovedCallback(
      () => cache.evict(key, includeLive: false),
    );
    stream.addEphemeralErrorListener((_, _) => cache.evict(key));
    return stream;
  }

  static Future<ImageInfo> _read(_ImageKey key) async {
    final (store, name, side) = key;
    final bytes = await store.read(name);
    return ImageInfo(
      image: await decodeAttachmentImage(
        bytes,
        themeImageFormat(name),
        side: side,
      ),
    );
  }
}

class ThemeAssets extends InheritedWidget {
  const ThemeAssets({super.key, required this.store, required super.child});
  final ThemeImageStore? store;

  static ThemeImageStore? of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<ThemeAssets>()?.store;

  @override
  bool updateShouldNotify(ThemeAssets oldWidget) => store != oldWidget.store;
}

/// Images are decoded only when displayed, to a bounded display resolution.
class ThemeImage extends StatelessWidget {
  const ThemeImage({
    super.key,
    required this.path,
    this.size,
    this.background = false,
    this.fallback = const SizedBox.shrink(),
  });
  final String path;
  final double? size;
  final bool background;
  final Widget fallback;

  @override
  Widget build(BuildContext context) {
    final store = ThemeAssets.of(context);
    if (store == null) return fallback;
    final logicalSide = size ?? MediaQuery.sizeOf(context).longestSide;
    final backdrop = background ? ClientAppearance.of(context).backdrop : null;
    return ExcludeSemantics(
      child: Image(
        image: store.image(
          path,
          logicalSide * MediaQuery.devicePixelRatioOf(context),
          background: background,
        ),
        width: size,
        height: size,
        fit: backdrop?.imageFit ?? BoxFit.contain,
        alignment: backdrop?.alignment ?? Alignment.center,
        opacity: backdrop == null
            ? null
            : AlwaysStoppedAnimation(backdrop.imageOpacity),
        gaplessPlayback: false,
        errorBuilder: (_, _, _) => fallback,
      ),
    );
  }
}

/// A passive background shared by the workspace and the editor preview.
class WorkspaceBackdrop extends StatelessWidget {
  const WorkspaceBackdrop({super.key, this.preview});
  final ThemePicture? preview;

  @override
  Widget build(BuildContext context) {
    final appearance = ClientAppearance.of(context);
    final backdrop = appearance.backdrop;
    final gradient = backdrop.gradient;
    final showImage = appearance.showsBackground;
    if (gradient == null && !showImage) return const SizedBox.shrink();
    return IgnorePointer(
      child: DecoratedBox(
        decoration: BoxDecoration(gradient: gradient),
        child: !showImage
            ? null
            : preview == null
            ? ThemeImage(
                path: appearance.images['background']!,
                background: true,
              )
            : _DraftBackdrop(preview!),
      ),
    );
  }
}

/// Unsaved pictures never enter the shared image cache. Replacing a picture
/// changes its key, so a late decode belongs only to the retired preview.
class _DraftBackdrop extends StatefulWidget {
  _DraftBackdrop(this.picture) : super(key: ObjectKey(picture));
  final ThemePicture picture;

  @override
  State<_DraftBackdrop> createState() => _DraftBackdropState();
}

class _DraftBackdropState extends State<_DraftBackdrop> {
  ui.Image? _image;

  @override
  void initState() {
    super.initState();
    unawaited(_decode(widget.picture));
  }

  Future<void> _decode(ThemePicture picture) async {
    final ui.Image image;
    try {
      image = await decodeAttachmentImage(
        picture.bytes,
        themeImageFormat(picture.name),
        side: 512,
      );
    } catch (_) {
      // A background is optional. The gradient remains visible.
      return;
    }
    if (!mounted) {
      image.dispose();
      return;
    }
    setState(() => _image = image);
  }

  @override
  void dispose() {
    _image?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final backdrop = ClientAppearance.of(context).backdrop;
    return RawImage(
      image: _image,
      fit: backdrop.imageFit,
      alignment: backdrop.alignment,
      opacity: AlwaysStoppedAnimation(backdrop.imageOpacity),
    );
  }
}
