import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'local_media.dart';

/// Owns the source channel for exactly one preview.
class MediaSurface extends StatefulWidget {
  const MediaSurface({
    super.key,
    required this.media,
    required this.onConnected,
  });

  final LocalMedia media;
  final ValueChanged<MethodChannel?> onConnected;

  @override
  State<MediaSurface> createState() => _MediaSurfaceState();
}

class _MediaSurfaceState extends State<MediaSurface> {
  static const _type = 'app.ekdys/media';

  static int _sequence = 0;
  late final _id = ++_sequence;
  late final _source = MethodChannel('$_type/source/$_id');
  MethodChannel? _desktopPlayer;
  int? _texture;

  @override
  void initState() {
    super.initState();
    _source.setMethodCallHandler((call) async {
      if (call.method != 'read') throw MissingPluginException();
      if (call.arguments case [final int offset, final int length]) {
        final bytes = await widget.media.content.readAt(offset, length);
        if (mounted) return bytes;
        bytes.fillRange(0, bytes.length, 0);
      }
      return null;
    });
    if (Platform.isLinux || Platform.isWindows) {
      unawaited(_openDesktopPlayer());
    }
  }

  Future<void> _openDesktopPlayer() async {
    final media = widget.media;
    final video = media.aspectRatio != null;
    final player = MethodChannel('$_type/$_id');
    int? texture;
    try {
      texture = await const MethodChannel(_type).invokeMethod<int>('create', {
        'id': _id,
        'size': media.content.size,
        'audio': media.hasAudio,
        'video': video,
      });
    } on MissingPluginException {
      // Built without the system playback backend.
    } on PlatformException {
      // The host could not start this decoder.
    }
    if (texture == null) {
      if (mounted) widget.onConnected(null);
      return;
    }
    if (!mounted) {
      await player.invokeMethod<void>('dispose');
      return;
    }
    _desktopPlayer = player;
    if (video) setState(() => _texture = texture);
    widget.onConnected(player);
  }

  @override
  void dispose() {
    _source.setMethodCallHandler(null);
    if (_desktopPlayer case final player?) {
      unawaited(player.invokeMethod<void>('dispose'));
    }
    super.dispose();
  }

  void _connected(int id) {
    if (mounted) widget.onConnected(MethodChannel('$_type/$id'));
  }

  @override
  Widget build(BuildContext context) {
    if (Platform.isLinux || Platform.isWindows) {
      final texture = _texture;
      return texture == null
          ? const SizedBox.shrink()
          : Texture(textureId: texture);
    }
    const codec = StandardMessageCodec();
    final params = {
      'source': _source.name,
      'size': widget.media.content.size,
      'format': widget.media.aspectRatio == null ? 'audio' : 'video',
    };
    if (Platform.isIOS) {
      return UiKitView(
        viewType: _type,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: _connected,
      );
    }
    if (Platform.isMacOS) {
      return AppKitView(
        viewType: _type,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: _connected,
      );
    }
    if (Platform.isAndroid) {
      return AndroidView(
        viewType: _type,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: _connected,
      );
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) widget.onConnected(null);
    });
    return const SizedBox.shrink();
  }
}
